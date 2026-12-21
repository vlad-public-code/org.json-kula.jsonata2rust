//! Serialisation of values (SPEC D11): straight to an `io::Write`, to a `String`, to an owned
//! `serde_json::Value`, and via `serde::Serialize`.
//!
//! Semantics follow `JSON.stringify` as used by jsonata (`$string` and result serialisation):
//! * `Undefined` is omitted from objects and filtered out of arrays; a top-level `Undefined`
//!   writes nothing.
//! * Functions and regexes serialise as `""`.
//! * `-0` writes `0`; numbers use JS `Number.prototype.toString`. With
//!   [`JsonOptions::normalise_numbers`] non-integers first go through `toPrecision(15)` exactly as
//!   `$string` does.
//! * NaN / infinite numbers are errors (`D3001` at top level, `D1001` nested, as in jsonata's
//!   `$string`/`isNumeric`).
//! * Strings are escaped like `JSON.stringify` (`"` `\` control characters; U+2028/2029 and DEL
//!   are written raw).
//!
//! # Size of the output
//! A value built during an evaluation can share sub-values (`$c := ...; {"a": $c, "b": $c}`),
//! so its text can be exponentially larger than the arena it lives in. [`JsonOptions::max_bytes`]
//! stops a serialisation with `D1015` once the text would exceed it;
//! [`Value::to_json_string`] applies [`MAX_STRING_BYTES`](crate::runtime::ctx::MAX_STRING_BYTES)
//! by default and [`Value::to_json_string_limited`] / [`Value::write_json_limited`] take an
//! explicit cap: use them on results of untrusted expressions. [`Value::write_json`] into a
//! writer that fails also stops at the first failing write.
//!
//! Safe code only.

use std::io::Write;

use crate::error::Result;
use crate::runtime::err;
use crate::runtime::number::{js_number_to_buf, normalise_15, NumBuf};
use crate::runtime::value::{Value, View};

/// Serialisation options. `#[non_exhaustive]`: start from `default()` or
/// [`JsonOptions::for_string`] and use the `with_*` methods.
#[derive(Clone, Copy, Debug, Default)]
#[non_exhaustive]
pub struct JsonOptions {
    /// Apply `Number(x.toPrecision(15))` to non-integer numbers (what `$string` does).
    pub normalise_numbers: bool,
    /// Pretty-print with this many spaces per level (0 = compact), like `JSON.stringify(v, f, n)`;
    /// values above [`MAX_INDENT`] count as `MAX_INDENT`, as in JavaScript.
    pub indent: usize,
    /// Stop with `D1015` once the text would exceed this many bytes (0 = no cap, except that
    /// [`Value::to_json_string_opts`] then applies
    /// [`MAX_STRING_BYTES`](crate::runtime::ctx::MAX_STRING_BYTES)).
    pub max_bytes: usize,
}

/// Largest indentation `JSON.stringify` uses (larger values are clamped to it).
pub const MAX_INDENT: usize = 10;

/// Default node budget of `Value::to_serde` (2^26 nodes, several GiB of `serde_json::Value`).
pub const MAX_SERDE_NODES: usize = 1 << 26;

impl JsonOptions {
    /// Options used by the `$string` builtin.
    pub const fn for_string(prettify: bool) -> Self {
        JsonOptions { normalise_numbers: true, indent: if prettify { 2 } else { 0 }, max_bytes: 0 }
    }
    /// Same options with [`max_bytes`](Self::max_bytes) set.
    pub const fn with_max_bytes(mut self, n: usize) -> Self {
        self.max_bytes = n;
        self
    }
    /// Same options with this indentation (0 = compact).
    pub const fn with_indent(mut self, indent: usize) -> Self {
        self.indent = indent;
        self
    }
    /// Same options with number normalisation on or off.
    pub const fn with_normalise_numbers(mut self, on: bool) -> Self {
        self.normalise_numbers = on;
        self
    }
}

const FLUSH_AT: usize = 16 * 1024;

struct Out<'w> {
    w: &'w mut dyn Write,
    buf: Vec<u8>,
    opts: JsonOptions,
    /// cap on the total text (`usize::MAX` = none)
    max: usize,
    /// bytes already handed to `w`
    written: usize,
    /// `buf` is the result itself (`to_json_string`): never flushed, so the text is not copied
    /// from a staging buffer into a second growing one
    direct: bool,
}

/// The `D1015` of a serialisation that would exceed its cap.
fn too_large(max: usize) -> Box<crate::error::JsonataError> {
    Box::new(crate::error::JsonataError {
        code: "D1015".into(),
        position: 0,
        token: None,
        value: Some(max.to_string()),
        message: format!("The JSON text would exceed the maximum size of {max} bytes"),
    })
}

fn io_err(e: std::io::Error) -> Box<crate::error::JsonataError> {
    err("J0002", &format!("I/O error while writing JSON: {e}"))
}

impl<'w> Out<'w> {
    fn flush(&mut self) -> Result<()> {
        if !self.buf.is_empty() && !self.direct {
            self.w.write_all(&self.buf).map_err(io_err)?;
            self.written += self.buf.len();
            self.buf.clear();
        }
        Ok(())
    }

    /// After every value: flush a full buffer, stop at the cap.
    #[inline]
    fn check(&mut self) -> Result<()> {
        if self.written.saturating_add(self.buf.len()) > self.max {
            return Err(too_large(self.max));
        }
        if self.direct {
            // grow the result by half its size (not doubling) and never far past the cap: peak
            // about 1.5x the text instead of up to 2x
            let (len, cap) = (self.buf.len(), self.buf.capacity());
            if cap - len < FLUSH_AT {
                let want = (cap / 2).max(4 * FLUSH_AT).min(self.max.saturating_sub(len).saturating_add(2 * FLUSH_AT));
                self.buf.reserve_exact(want);
            }
        } else if self.buf.len() >= FLUSH_AT {
            self.flush()?;
        }
        Ok(())
    }

    fn newline(&mut self, depth: usize) {
        if self.opts.indent > 0 {
            self.buf.push(b'\n');
            self.buf.resize(self.buf.len() + depth * self.opts.indent, b' ');
        }
    }

    fn string(&mut self, s: &str) {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let b = s.as_bytes();
        self.buf.push(b'"');
        let mut start = 0;
        for (i, &c) in b.iter().enumerate() {
            let esc: Option<&[u8]> = match c {
                b'"' => Some(b"\\\""),
                b'\\' => Some(b"\\\\"),
                b'\n' => Some(b"\\n"),
                b'\r' => Some(b"\\r"),
                b'\t' => Some(b"\\t"),
                0x08 => Some(b"\\b"),
                0x0c => Some(b"\\f"),
                0..=0x1f => None,
                _ => continue,
            };
            self.buf.extend_from_slice(&b[start..i]);
            match esc {
                Some(e) => self.buf.extend_from_slice(e),
                None => {
                    self.buf.extend_from_slice(b"\\u00");
                    self.buf.push(HEX[(c >> 4) as usize]);
                    self.buf.push(HEX[(c & 15) as usize]);
                }
            }
            start = i + 1;
        }
        self.buf.extend_from_slice(&b[start..]);
        self.buf.push(b'"');
    }

    fn number(&mut self, n: f64, top: bool) -> Result<()> {
        if n.is_nan() && !top && self.opts.normalise_numbers {
            // `$string`: jsonata's replacer leaves NaN alone (`isNumeric` is false for it) and
            // `JSON.stringify` writes it as `null`
            self.buf.extend_from_slice(b"null");
            return Ok(());
        }
        if !n.is_finite() {
            let (code, msg) = if top {
                ("D3001", "Attempting to invoke string function on Infinity or NaN")
            } else {
                ("D1001", "Number out of range")
            };
            let mut e = err(code, msg);
            e.value = Some(crate::runtime::number::js_number_to_string(n));
            return Err(e);
        }
        let n = if self.opts.normalise_numbers { normalise_15(n) } else { n };
        let mut nb = NumBuf::new();
        js_number_to_buf(n, &mut nb);
        self.buf.extend_from_slice(nb.as_bytes());
        Ok(())
    }

    /// Returns `false` if nothing was written (undefined).
    fn value(&mut self, v: View<'_>, depth: usize, top: bool) -> Result<bool> {
        match v {
            View::Undefined => return Ok(false),
            View::Null => self.buf.extend_from_slice(b"null"),
            View::Bool(true) => self.buf.extend_from_slice(b"true"),
            View::Bool(false) => self.buf.extend_from_slice(b"false"),
            View::Num(n) => self.number(n, top)?,
            View::Str(s) => self.string(s),
            View::Func(_) => self.buf.extend_from_slice(b"\"\""),
            View::Arr(_) | View::Obj(_) if crate::runtime::stack::exhausted() => {
                return Err(err("D1011", "Value nested too deeply to serialise"));
            }
            // inside a timed evaluation: out of time (the evaluation reports D1012)
            View::Arr(_) | View::Obj(_) if crate::runtime::budget::tick() => {
                return Err(err("D1012", "Evaluation timeout"));
            }
            View::Arr(a) => {
                self.buf.push(b'[');
                let mut first = true;
                for e in a.iter() {
                    let ev = e.view();
                    if matches!(ev, View::Undefined) {
                        continue;
                    }
                    if !first {
                        self.buf.push(b',');
                    }
                    first = false;
                    self.newline(depth + 1);
                    self.value(ev, depth + 1, false)?;
                }
                if !first {
                    self.newline(depth);
                }
                self.buf.push(b']');
            }
            View::Obj(o) => {
                self.buf.push(b'{');
                let mut first = true;
                for (k, e) in o.iter() {
                    let ev = e.view();
                    if matches!(ev, View::Undefined) {
                        continue;
                    }
                    if !first {
                        self.buf.push(b',');
                    }
                    first = false;
                    self.newline(depth + 1);
                    self.string(k);
                    self.buf.push(b':');
                    if self.opts.indent > 0 {
                        self.buf.push(b' ');
                    }
                    self.value(ev, depth + 1, false)?;
                }
                if !first {
                    self.newline(depth);
                }
                self.buf.push(b'}');
            }
        }
        self.check()?;
        Ok(true)
    }
}

/// JSON text of `v` cut to at most `max` bytes (at a character boundary, then `…`), for error
/// messages; `None` when `v` cannot be serialised (NaN, nested too deeply).
pub(crate) fn json_snippet(v: Value<'_>, max: usize) -> Option<String> {
    let mut text = Vec::new();
    let mut out =
        Out { w: &mut text, buf: Vec::with_capacity(64), opts: JsonOptions::default(), max, written: 0, direct: false };
    let r = out.value(v.view(), 0, true);
    let rest = std::mem::take(&mut out.buf);
    text.extend_from_slice(&rest);
    match r {
        Ok(_) => String::from_utf8(text).ok(),
        Err(e) if e.code == "D1015" => {
            let mut end = max.min(text.len());
            while end > 0 && end < text.len() && (text[end] & 0xC0) == 0x80 {
                end -= 1;
            }
            text.truncate(end);
            let mut s = String::from_utf8(text).ok()?;
            s.push('…');
            Some(s)
        }
        Err(_) => None,
    }
}

impl<'a> Value<'a> {
    /// Write compact JSON. `Undefined` writes nothing.
    pub fn write_json(&self, w: &mut dyn Write) -> Result<()> {
        self.write_json_opts(w, JsonOptions::default())
    }

    /// [`write_json`](Self::write_json) with explicit [`JsonOptions`] (indentation, size cap).
    pub fn write_json_opts(&self, w: &mut dyn Write, opts: JsonOptions) -> Result<()> {
        let opts = JsonOptions { indent: opts.indent.min(MAX_INDENT), ..opts };
        let max = if opts.max_bytes == 0 { usize::MAX } else { opts.max_bytes };
        let mut out = Out { w, buf: Vec::with_capacity(256), opts, max, written: 0, direct: false };
        out.value(self.view(), 0, true)?;
        out.flush()
    }

    /// [`write_json`](Self::write_json) that stops with `D1015` once more than `max_bytes`
    /// would be written. Use it (or [`to_json_string_limited`](Self::to_json_string_limited))
    /// for results of untrusted expressions: see the module docs.
    pub fn write_json_limited(&self, w: &mut dyn Write, max_bytes: usize) -> Result<()> {
        self.write_json_opts(w, JsonOptions::default().with_max_bytes(max_bytes.max(1)))
    }

    /// Compact JSON text (empty string for `Undefined`). Text longer than
    /// [`MAX_STRING_BYTES`](crate::runtime::ctx::MAX_STRING_BYTES) gives `D1015`.
    pub fn to_json_string(&self) -> Result<String> {
        self.to_json_string_opts(JsonOptions::default())
    }

    /// [`to_json_string`](Self::to_json_string) that stops with `D1015` once the text would
    /// exceed `max_bytes`.
    pub fn to_json_string_limited(&self, max_bytes: usize) -> Result<String> {
        self.to_json_string_opts(JsonOptions::default().with_max_bytes(max_bytes.max(1)))
    }

    /// [`to_json_string`](Self::to_json_string) with explicit [`JsonOptions`]
    /// (`max_bytes == 0` means [`MAX_STRING_BYTES`](crate::runtime::ctx::MAX_STRING_BYTES) here).
    pub fn to_json_string_opts(&self, opts: JsonOptions) -> Result<String> {
        let opts = if opts.max_bytes == 0 { opts.with_max_bytes(crate::runtime::ctx::MAX_STRING_BYTES) } else { opts };
        let opts = JsonOptions { indent: opts.indent.min(MAX_INDENT), ..opts };
        let mut sink = std::io::sink();
        let mut out =
            Out { w: &mut sink, buf: Vec::with_capacity(256), opts, max: opts.max_bytes, written: 0, direct: true };
        out.value(self.view(), 0, true)?;
        let mut v = out.buf;
        // a large text keeps at most a quarter of slack
        if v.capacity() > 4096 && v.capacity() > v.len() + v.len() / 4 {
            v.shrink_to_fit();
        }
        // Only valid UTF-8 is ever written (inputs are `str`).
        String::from_utf8(v).map_err(|e| err("J0002", &e.to_string()))
    }
}

#[cfg(feature = "serde_json")]
mod serde_impl {
    use super::*;
    use crate::runtime::value::{Value, View};
    use serde::ser::{Error as _, SerializeMap, SerializeSeq};
    use serde::{Serialize, Serializer};

    fn num_to_serde(n: f64) -> Option<serde_json::Number> {
        if !n.is_finite() {
            return None;
        }
        if n.fract() == 0.0 && n.abs() < 9.007_199_254_740_992e15 {
            Some(serde_json::Number::from(n as i64))
        } else {
            serde_json::Number::from_f64(n)
        }
    }

    fn view_to_serde(v: View<'_>, top: bool, nodes: &mut usize) -> Result<Option<serde_json::Value>> {
        use serde_json::Value as J;
        if *nodes == 0 {
            return Err(Box::new(crate::error::JsonataError {
                code: "D1015".into(),
                position: 0,
                token: None,
                value: None,
                message: "The value has more nodes than the conversion allows".into(),
            }));
        }
        *nodes -= 1;
        Ok(Some(match v {
            View::Undefined => return Ok(None),
            View::Null => J::Null,
            View::Bool(b) => J::Bool(b),
            View::Num(n) => match num_to_serde(n) {
                Some(x) => J::Number(x),
                None => {
                    let mut e = err(if top { "D3001" } else { "D1001" }, "Number out of range");
                    e.value = Some(crate::runtime::number::js_number_to_string(n));
                    return Err(e);
                }
            },
            View::Str(s) => J::String(s.to_owned()),
            View::Func(_) => J::String(String::new()),
            View::Arr(_) | View::Obj(_) if crate::runtime::stack::exhausted() => {
                return Err(err("D1011", "Value nested too deeply to convert"));
            }
            View::Arr(_) | View::Obj(_) if crate::runtime::budget::tick() => {
                return Err(err("D1012", "Evaluation timeout"));
            }
            View::Arr(a) => {
                let mut out = Vec::with_capacity(a.len());
                for e in a.iter() {
                    if let Some(x) = view_to_serde(e.view(), false, nodes)? {
                        out.push(x);
                    }
                }
                J::Array(out)
            }
            View::Obj(o) => {
                let mut m = serde_json::Map::new();
                for (k, e) in o.iter() {
                    if let Some(x) = view_to_serde(e.view(), false, nodes)? {
                        m.insert(k.to_owned(), x);
                    }
                }
                J::Object(m)
            }
        }))
    }

    struct Ser<'a>(View<'a>);

    impl Serialize for Ser<'_> {
        fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
            match self.0 {
                View::Undefined => s.serialize_none(),
                View::Null => s.serialize_unit(),
                View::Bool(b) => s.serialize_bool(b),
                View::Num(n) => {
                    if !n.is_finite() {
                        return Err(S::Error::custom("Number out of range"));
                    }
                    if n.fract() == 0.0 && n.abs() < 9.007_199_254_740_992e15 {
                        s.serialize_i64(n as i64)
                    } else {
                        s.serialize_f64(n)
                    }
                }
                View::Str(x) => s.serialize_str(x),
                View::Func(_) => s.serialize_str(""),
                View::Arr(_) | View::Obj(_) if crate::runtime::stack::exhausted() => {
                    Err(S::Error::custom("Value nested too deeply to serialise"))
                }
                View::Arr(_) | View::Obj(_) if crate::runtime::budget::tick() => {
                    Err(S::Error::custom("Evaluation timeout"))
                }
                View::Arr(a) => {
                    let mut seq = s.serialize_seq(None)?;
                    for e in a.iter() {
                        let ev = e.view();
                        if !matches!(ev, View::Undefined) {
                            seq.serialize_element(&Ser(ev))?;
                        }
                    }
                    seq.end()
                }
                View::Obj(o) => {
                    let mut map = s.serialize_map(None)?;
                    for (k, e) in o.iter() {
                        let ev = e.view();
                        if !matches!(ev, View::Undefined) {
                            map.serialize_entry(k, &Ser(ev))?;
                        }
                    }
                    map.end()
                }
            }
        }
    }

    impl Serialize for Value<'_> {
        fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
            Ser(self.view()).serialize(s)
        }
    }

    impl<'a> Value<'a> {
        /// Owned `serde_json::Value`. `Undefined` becomes `Null`; integral numbers become JSON
        /// integers so that they print as `1`, not `1.0`. Note `serde_json::Map` is sorted
        /// unless the `preserve_order` feature is enabled.
        ///
        /// A value with more than [`MAX_SERDE_NODES`] nodes gives `D1015` (a value can share
        /// sub-values, so its tree can be far larger than the arena); see
        /// [`to_serde_limited`](Self::to_serde_limited).
        pub fn to_serde(&self) -> Result<serde_json::Value> {
            self.to_serde_limited(MAX_SERDE_NODES)
        }

        /// [`to_serde`](Self::to_serde) that gives `D1015` once more than `max_nodes` nodes
        /// (scalars, arrays, objects) would be built.
        pub fn to_serde_limited(&self, max_nodes: usize) -> Result<serde_json::Value> {
            let mut nodes = max_nodes;
            Ok(view_to_serde(self.view(), true, &mut nodes)?.unwrap_or(serde_json::Value::Null))
        }
    }
}
