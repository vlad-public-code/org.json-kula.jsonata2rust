//! String, regex and codec built-ins (SPEC D1, D15), ported from jsonata's `functions.js`.
//!
//! Layout: `mod.rs` (helpers, registration, the plain string functions), `regex.rs` (JS-regex
//! compilation, the matcher protocol, `$match/$contains/$split/$replace`), `codec.rs` (base64 and
//! URI functions), `tests.rs`.
//!
//! Conventions
//! * Arguments arrive already validated/coerced by the compiler (signature strings below). The
//!   functions are nevertheless defensive: a wrongly typed argument yields `T0410`.
//! * `min_args` counts the arguments the caller must write explicitly: a `-` in the signature
//!   means the first parameter can be filled from the context value, so it is not counted.
//! * Missing optional arguments are either absent from the slice or `Undefined`.
//! * String indexing is by Unicode code point (jsonata's `stringToArray`); `$length`,
//!   `$substring` and `$pad` have O(1) fast paths for ASCII strings (the `StrBox` flag).
//! * Substrings of the input are returned zero-copy (`Arena::str_ref`).
//! * `$match`/`$replace` positions (`index`, `start`, `end`) are UTF-16 code unit offsets like JS.

use crate::error::{JsonataError, Result};
use crate::runtime::ctx::Ctx;
use crate::runtime::number::{js_number_to_string, normalise_15};
use crate::runtime::value::{NativeFn, StrBox, Value};
use crate::runtime::JsonOptions;

pub mod codec;
pub mod regex;

#[cfg(test)]
mod tests;

#[allow(unused_imports)]
pub use regex::{compile_regex, regex_exec, regex_match, RawMatch};

// ---------------------------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------------------------

/// Error with code, message, token (function name) and value.
pub(crate) fn mkerr(code: &str, message: String, token: Option<&str>, value: Option<String>) -> Box<JsonataError> {
    Box::new(JsonataError { code: code.to_string(), position: 0, token: token.map(|t| t.to_string()), value, message })
}

pub(crate) fn t0410(fname: &str, idx: usize) -> Box<JsonataError> {
    mkerr(
        "T0410",
        format!("Argument {} of function {} does not match function signature", idx + 1, fname),
        Some(fname),
        None,
    )
}

#[inline]
pub(crate) fn arg<'a>(args: &[Value<'a>], i: usize) -> Value<'a> {
    args.get(i).copied().unwrap_or(Value::Undefined)
}

/// String argument: `Ok(None)` for undefined, `T0410` for other types.
#[inline]
pub(crate) fn str_box_arg<'a>(args: &[Value<'a>], i: usize, fname: &str) -> Result<Option<&'a StrBox<'a>>> {
    match arg(args, i) {
        Value::Undefined => Ok(None),
        Value::String(s) => Ok(Some(s)),
        _ => Err(t0410(fname, i)),
    }
}

#[inline]
pub(crate) fn num_arg(args: &[Value<'_>], i: usize, fname: &str) -> Result<Option<f64>> {
    match arg(args, i) {
        Value::Undefined => Ok(None),
        Value::Number(n) => Ok(Some(n)),
        _ => Err(t0410(fname, i)),
    }
}

/// Byte offset of code point index `n` (clamped to the end).
pub(crate) fn char_to_byte(s: &str, n: usize) -> usize {
    s.char_indices().nth(n).map(|(i, _)| i).unwrap_or(s.len())
}

/// JS `slice` index normalisation (ToIntegerOrInfinity, negatives count from the end).
fn rel_index(x: f64, len: usize) -> usize {
    if x.is_nan() {
        return 0;
    }
    let t = x.trunc();
    let l = len as f64;
    if t < 0.0 {
        (l + t).max(0.0) as usize
    } else {
        t.min(l) as usize
    }
}

// ---------------------------------------------------------------------------------------------
// registration
// ---------------------------------------------------------------------------------------------

macro_rules! native {
    ($id:ident, $name:expr, $min:expr, $max:expr, $f:path, $sig:expr) => {
        pub static $id: NativeFn = NativeFn { name: $name, min_args: $min, max_args: $max, call: $f };
    };
}

native!(STRING, "string", 0, 2, fn_string, "<x-b?:s>");
native!(LENGTH, "length", 0, 1, fn_length, "<s-:n>");
native!(SUBSTRING, "substring", 1, 3, fn_substring, "<s-nn?:s>");
native!(SUBSTRING_BEFORE, "substringBefore", 1, 2, fn_substring_before, "<s-s:s>");
native!(SUBSTRING_AFTER, "substringAfter", 1, 2, fn_substring_after, "<s-s:s>");
native!(UPPERCASE, "uppercase", 0, 1, fn_uppercase, "<s-:s>");
native!(LOWERCASE, "lowercase", 0, 1, fn_lowercase, "<s-:s>");
native!(TRIM, "trim", 0, 1, fn_trim, "<s-:s>");
native!(PAD, "pad", 1, 3, fn_pad, "<s-ns?:s>");
native!(CONTAINS, "contains", 1, 2, regex::fn_contains, "<s-(sf):b>");
native!(SPLIT, "split", 1, 3, regex::fn_split, "<s-(sf)n?:a<s>>");
native!(JOIN, "join", 1, 2, fn_join, "<a<s>s?:s>");
native!(MATCH, "match", 1, 3, regex::fn_match, "<s-f<s:o>n?:a<o>>");
native!(REPLACE, "replace", 2, 4, regex::fn_replace, "<s-(sf)(sf)n?:s>");
native!(BASE64ENCODE, "base64encode", 0, 1, codec::fn_base64encode, "<s-:s>");
native!(BASE64DECODE, "base64decode", 0, 1, codec::fn_base64decode, "<s-:s>");
native!(ENCODE_URL, "encodeUrl", 0, 1, codec::fn_encode_url, "<s-:s>");
native!(ENCODE_URL_COMPONENT, "encodeUrlComponent", 0, 1, codec::fn_encode_url_component, "<s-:s>");
native!(DECODE_URL, "decodeUrl", 0, 1, codec::fn_decode_url, "<s-:s>");
native!(DECODE_URL_COMPONENT, "decodeUrlComponent", 0, 1, codec::fn_decode_url_component, "<s-:s>");
native!(FORMAT_BASE, "formatBase", 0, 2, fn_format_base, "<n-n?:s>");

/// `(name, jsonata signature)` of every function registered here, verbatim from jsonata.js.
/// (`NativeFn` has no `signature` field yet; once it does, add it to the `native!` macro, which
/// already receives the signature string as its last parameter.)
#[allow(dead_code)] // kept for tests and tooling (crate-private)
pub const SIGNATURES: &[(&str, &str)] = &[
    ("string", "<x-b?:s>"),
    ("length", "<s-:n>"),
    ("substring", "<s-nn?:s>"),
    ("substringBefore", "<s-s:s>"),
    ("substringAfter", "<s-s:s>"),
    ("uppercase", "<s-:s>"),
    ("lowercase", "<s-:s>"),
    ("trim", "<s-:s>"),
    ("pad", "<s-ns?:s>"),
    ("contains", "<s-(sf):b>"),
    ("split", "<s-(sf)n?:a<s>>"),
    ("join", "<a<s>s?:s>"),
    ("match", "<s-f<s:o>n?:a<o>>"),
    ("replace", "<s-(sf)(sf)n?:s>"),
    ("base64encode", "<s-:s>"),
    ("base64decode", "<s-:s>"),
    ("encodeUrl", "<s-:s>"),
    ("encodeUrlComponent", "<s-:s>"),
    ("decodeUrl", "<s-:s>"),
    ("decodeUrlComponent", "<s-:s>"),
    ("formatBase", "<n-n?:s>"),
];

pub fn register(t: &mut Vec<&'static NativeFn>) {
    t.extend_from_slice(&[
        &STRING,
        &LENGTH,
        &SUBSTRING,
        &SUBSTRING_BEFORE,
        &SUBSTRING_AFTER,
        &UPPERCASE,
        &LOWERCASE,
        &TRIM,
        &PAD,
        &CONTAINS,
        &SPLIT,
        &JOIN,
        &MATCH,
        &REPLACE,
        &BASE64ENCODE,
        &BASE64DECODE,
        &ENCODE_URL,
        &ENCODE_URL_COMPONENT,
        &DECODE_URL,
        &DECODE_URL_COMPONENT,
        &FORMAT_BASE,
    ]);
}

// ---------------------------------------------------------------------------------------------
// $string
// ---------------------------------------------------------------------------------------------

fn fn_string<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let v = arg(args, 0);
    let prettify = matches!(arg(args, 1), Value::Bool(true));
    match v {
        Value::Undefined => Ok(Value::Undefined),
        Value::String(_) => Ok(v),
        Value::Function(_) | Value::Regex(_) => Ok(ctx.arena.str("")),
        Value::Number(n) => {
            if !n.is_finite() {
                return Err(mkerr(
                    "D3001",
                    "Attempting to invoke string function on Infinity or NaN".into(),
                    Some("string"),
                    Some(js_number_to_string(n)),
                ));
            }
            let mut nb = crate::runtime::number::NumBuf::new();
            crate::runtime::number::js_number_to_buf(normalise_15(n), &mut nb);
            Ok(ctx.arena.str(nb.as_str()))
        }
        _ => {
            // a value built at run time can share sub-values (`[$a, $a]`), so its text can be
            // far larger than the arena: the writer stops at the output budget
            let s = crate::runtime::path::json_text_capped(ctx, v, JsonOptions::for_string(prettify), "string")?;
            Ok(ctx.arena.str(&s))
        }
    }
}

// ---------------------------------------------------------------------------------------------
// simple string functions
// ---------------------------------------------------------------------------------------------

fn fn_length<'a>(_ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(match str_box_arg(args, 0, "length")? {
        None => Value::Undefined,
        Some(s) => Value::Number(s.char_len() as f64),
    })
}

fn fn_substring<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let sb = match str_box_arg(args, 0, "substring")? {
        None => return Ok(Value::Undefined),
        Some(s) => s,
    };
    let mut start = num_arg(args, 1, "substring")?.unwrap_or(0.0);
    let length = num_arg(args, 2, "substring")?;
    let len = sb.char_len();
    if (len as f64) + start < 0.0 {
        start = 0.0;
    }
    let (a, b) = match length {
        Some(l) => {
            if l <= 0.0 {
                return Ok(ctx.arena.str(""));
            }
            let end = if start >= 0.0 { start + l } else { len as f64 + start + l };
            (rel_index(start, len), rel_index(end, len))
        }
        None => (rel_index(start, len), len),
    };
    if b <= a {
        return Ok(ctx.arena.str(""));
    }
    if a == 0 && b == len {
        return Ok(Value::String(sb));
    }
    let s = sb.as_str();
    let sub = if sb.is_ascii() { &s[a..b] } else { &s[char_to_byte(s, a)..char_to_byte(s, b)] };
    Ok(ctx.arena.str_ref(sub))
}

fn fn_substring_before<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let sb = match str_box_arg(args, 0, "substringBefore")? {
        None => return Ok(Value::Undefined),
        Some(s) => s,
    };
    let chars = str_box_arg(args, 1, "substringBefore")?.map(|c| c.as_str()).unwrap_or("undefined");
    let s = sb.as_str();
    Ok(match s.find(chars) {
        Some(p) => ctx.arena.str_ref(&s[..p]),
        None => Value::String(sb),
    })
}

fn fn_substring_after<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let sb = match str_box_arg(args, 0, "substringAfter")? {
        None => return Ok(Value::Undefined),
        Some(s) => s,
    };
    let chars = str_box_arg(args, 1, "substringAfter")?.map(|c| c.as_str()).unwrap_or("undefined");
    let s = sb.as_str();
    Ok(match s.find(chars) {
        Some(p) => ctx.arena.str_ref(&s[p + chars.len()..]),
        None => Value::String(sb),
    })
}

fn fn_uppercase<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let sb = match str_box_arg(args, 0, "uppercase")? {
        None => return Ok(Value::Undefined),
        Some(s) => s,
    };
    let s = sb.as_str();
    if sb.is_ascii() {
        // in the arena, no system allocation (perf-log 7th entry)
        if !s.bytes().any(|b| b.is_ascii_lowercase()) {
            return Ok(Value::String(sb));
        }
        let out = ctx.arena.bump().alloc_str(s);
        out.make_ascii_uppercase();
        return Ok(ctx.arena.str_from_arena(out));
    }
    let r = s.to_uppercase();
    if r == s {
        return Ok(Value::String(sb));
    }
    Ok(ctx.arena.str(&r))
}

fn fn_lowercase<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let sb = match str_box_arg(args, 0, "lowercase")? {
        None => return Ok(Value::Undefined),
        Some(s) => s,
    };
    let s = sb.as_str();
    if sb.is_ascii() {
        if !s.bytes().any(|b| b.is_ascii_uppercase()) {
            return Ok(Value::String(sb));
        }
        let out = ctx.arena.bump().alloc_str(s);
        out.make_ascii_lowercase();
        return Ok(ctx.arena.str_from_arena(out));
    }
    let r = s.to_lowercase();
    if r == s {
        return Ok(Value::String(sb));
    }
    Ok(ctx.arena.str(&r))
}

fn fn_trim<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let sb = match str_box_arg(args, 0, "trim")? {
        None => return Ok(Value::Undefined),
        Some(s) => s,
    };
    let s = sb.as_str();
    // normalise runs of [ \t\n\r] to one space, then strip one leading / trailing space
    let mut out = String::with_capacity(s.len());
    let mut in_ws = false;
    for c in s.chars() {
        if matches!(c, ' ' | '\t' | '\n' | '\r') {
            if !in_ws {
                out.push(' ');
            }
            in_ws = true;
        } else {
            in_ws = false;
            out.push(c);
        }
    }
    let mut r: &str = &out;
    if let Some(x) = r.strip_prefix(' ') {
        r = x;
    }
    if let Some(x) = r.strip_suffix(' ') {
        r = x;
    }
    if r == s {
        return Ok(Value::String(sb));
    }
    Ok(ctx.arena.str(r))
}

fn fn_pad<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let sb = match str_box_arg(args, 0, "pad")? {
        None => return Ok(Value::Undefined),
        Some(s) => s,
    };
    let width = num_arg(args, 1, "pad")?.unwrap_or(f64::NAN).trunc();
    let ch = match str_box_arg(args, 2, "pad")? {
        Some(c) if !c.as_str().is_empty() => c.as_str(),
        _ => " ",
    };
    let pad_len = width.abs() - sb.char_len() as f64;
    if !(pad_len > 0.0) {
        return Ok(Value::String(sb));
    }
    let s = sb.as_str();
    // exact size of the result: whole repetitions of `ch` plus a prefix of it
    let ch_chars = ch.chars().count();
    let pad_bytes = if pad_len >= (crate::runtime::ctx::MAX_STRING_BYTES as f64) {
        usize::MAX // at least one byte per code point: too large in any case
    } else {
        let pad_len = pad_len as usize;
        let prefix: usize = ch.chars().take(pad_len % ch_chars).map(char::len_utf8).sum();
        (pad_len / ch_chars).saturating_mul(ch.len()).saturating_add(prefix)
    };
    ctx.check_output(pad_bytes.saturating_add(s.len()), "pad")?;
    let pad_len = pad_len as usize;
    // built in the arena at its final size
    let mut out = bumpalo::collections::String::with_capacity_in(pad_bytes + s.len(), ctx.arena.bump());
    if width > 0.0 {
        out.push_str(s);
    }
    out.extend(ch.chars().cycle().take(pad_len));
    if width < 0.0 {
        out.push_str(s);
    }
    Ok(ctx.arena.str_from_arena(out.into_bump_str()))
}

fn fn_join<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let strs = arg(args, 0);
    let sep = match str_box_arg(args, 1, "join")? {
        Some(s) => s.as_str(),
        None => "",
    };
    match strs {
        Value::Undefined => Ok(Value::Undefined),
        Value::String(_) => Ok(strs),
        _ if strs.is_array() => {
            // size the result exactly, build it in the arena (no system allocation)
            let mut total = 0usize;
            let mut count = 0usize;
            for v in strs.array_iter(ctx.arena) {
                match v {
                    Value::String(s) => total += s.byte_len(),
                    Value::Null | Value::Undefined => {}
                    _ => {
                        return Err(mkerr(
                            "T0412",
                            "Argument 1 of function join must be an array of string".into(),
                            Some("join"),
                            None,
                        ))
                    }
                }
                count += 1;
            }
            total = total.saturating_add(sep.len().saturating_mul(count.saturating_sub(1)));
            ctx.check_output(total, "join")?;
            let mut out = bumpalo::collections::String::with_capacity_in(total, ctx.arena.bump());
            for (i, v) in strs.array_iter(ctx.arena).enumerate() {
                if i > 0 {
                    out.push_str(sep);
                }
                if let Value::String(s) = v {
                    out.push_str(s.as_str());
                }
            }
            Ok(ctx.arena.str_from_arena(out.into_bump_str()))
        }
        _ => Err(t0410("join", 0)),
    }
}

// ---------------------------------------------------------------------------------------------
// $formatBase
// ---------------------------------------------------------------------------------------------

/// jsonata's `round(arg)` without precision: round half to even.
fn round_half_even(x: f64) -> f64 {
    crate::runtime::builtins::numeric::round_half_even(x, None)
}

fn fn_format_base<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let value = match num_arg(args, 0, "formatBase")? {
        None => return Ok(Value::Undefined),
        Some(v) => round_half_even(v),
    };
    let radix = match num_arg(args, 1, "formatBase")? {
        None => 10.0,
        Some(r) => round_half_even(r),
    };
    if radix < 2.0 || radix > 36.0 || radix.is_nan() {
        return Err(mkerr(
            "D3100",
            format!(
                "The radix of the formatBase function must be between 2 and 36.  It was given {}",
                js_number_to_string(radix)
            ),
            Some("formatBase"),
            Some(js_number_to_string(radix)),
        ));
    }
    let radix = radix as u32;
    if value.is_nan() {
        return Ok(ctx.arena.str("NaN"));
    }
    if value.is_infinite() {
        return Ok(ctx.arena.str(if value > 0.0 { "Infinity" } else { "-Infinity" }));
    }
    if radix == 10 {
        // `Number#toString(10)` is plain `ToString` (`1e21` gives "1e+21")
        return Ok(ctx.arena.str(&js_number_to_string(value)));
    }
    let neg = value < 0.0;
    // V8's `DoubleToRadixCString` for an integer (`value` is already rounded): digits that a
    // double cannot represent (while `integer / radix >= 2^53`) are written as `0`; below that
    // every step is exact
    let mut integer = value.abs();
    let r = radix as f64;
    let mut digits: Vec<u8> = Vec::new();
    const TWO_53: f64 = 9_007_199_254_740_992.0;
    while integer / r >= TWO_53 {
        integer /= r;
        digits.push(b'0');
    }
    loop {
        let rem = integer % r;
        digits.push(std::char::from_digit(rem as u32, radix).unwrap_or('0') as u8);
        integer = (integer - rem) / r;
        if integer <= 0.0 {
            break;
        }
    }
    if neg {
        digits.push(b'-');
    }
    digits.reverse();
    Ok(ctx.arena.str(std::str::from_utf8(&digits).unwrap()))
}
