//! `Document`: JSON ingested straight into the arena representation (SPEC D11).
//!
//! # Unsafe
//! A `Document` is self-referential: its root `Value` points into the `Bump` it owns and into
//! shapes owned by the `EngineInner` it holds an `Arc` to. We store the root as `Value<'static>`
//! and only ever hand it out re-borrowed for the lifetime of `&self` (see `root`). Three `unsafe`
//! items exist, each with a SAFETY comment: the lifetime extension in `Document::parse` and
//! `unsafe impl Sync for Document`, plus one `assume_init` read in `root`.

use std::mem::MaybeUninit;
use std::sync::Arc;

use bumpalo::Bump;

use crate::error::{JsonataError, Result};
use crate::runtime::arena::make_object;
use crate::runtime::shape::{EngineInner, Shape};
use crate::runtime::value::{ArrayData, DictKeys, ObjectData, StrBox, Value};

/// Maximum nesting depth accepted by the parser.
pub const MAX_DEPTH: usize = 256;

/// An immutable, ingested JSON document. `Send + Sync`; share by reference or `Arc`.
pub struct Document {
    // Field order matters for drop order only cosmetically: `Value` has no destructor.
    /// Kept in `MaybeUninit` so that moving/dropping a `Document` does not (under Stacked
    /// Borrows' field retagging) assert that the references inside `root` stay valid; they point
    /// into `bump`, which is freed by this very struct's drop.
    root: MaybeUninit<Value<'static>>,
    /// Owns the document's values. Never touched after `parse` (not even read) until drop, except
    /// by `shrink_to_fit(&mut self)`, which replaces it.
    bump: Bump,
    /// `bump.allocated_bytes()` measured at the end of `parse`.
    bytes: usize,
    engine: Arc<EngineInner>,
}

// SAFETY: `Bump` is `!Sync` only because allocation mutates interior state. After `parse`
// returns, only `shrink_to_fit(&mut self)` (exclusive access) touches `bump` (its size is stored
// in `bytes`) and no `&Bump` is ever exposed, so concurrent shared access only reads the immutable values it holds. All other
// fields are `Sync`.
unsafe impl Sync for Document {}

impl Document {
    /// Parse JSON text (bytes must be valid UTF-8). [`Engine::parse_json`](crate::Engine::parse_json)
    /// is the public entry point.
    pub(crate) fn parse(engine: &Arc<EngineInner>, input: &[u8]) -> Result<Document> {
        let text = std::str::from_utf8(input)
            .map_err(|e| json_err(&format!("invalid UTF-8 at byte {}", e.valid_up_to()), e.valid_up_to()))?;
        let bump = Bump::new();
        // escaped object keys only live until their object is built
        let keys = Bump::new();
        let root: Value<'_> = {
            let mut p = Parser {
                s: text,
                b: text.as_bytes(),
                keys: &keys,
                pos: 0,
                bump: &bump,
                engine: &**engine,
                vals: Vec::new(),
                pairs: Vec::new(),
                tmp: String::new(),
            };
            p.parse_document()?
        };
        drop(keys);
        // SAFETY: `root` only contains references into `bump` (heap chunks that stay put when
        // the `Bump` struct itself is moved into the Document) and into shapes owned by
        // `engine`, which the Document keeps alive through its `Arc`. The parser's types prove
        // that no reference into the input text or the key scratch reaches a value: they have
        // the lifetime `'s`, values have the unrelated lifetime `'b` of `bump`.
        // Both targets outlive every reborrow handed out by `root(&self)`, which shortens the
        // lifetime back to `&self`.
        let root: Value<'static> = unsafe { std::mem::transmute::<Value<'_>, Value<'static>>(root) };
        let bytes = bump.allocated_bytes();
        Ok(Document { root: MaybeUninit::new(root), bump, bytes, engine: engine.clone() })
    }

    /// Root value, valid for as long as the document is borrowed.
    #[inline]
    pub fn root(&self) -> Value<'_> {
        // SAFETY: `root` was initialised in `parse` and is never written afterwards; `Value`
        // is `Copy`, so reading it out is a plain copy. The lifetime is shortened to `&self`.
        unsafe { self.root.assume_init() }
    }

    /// The engine storage this document's keys and shapes belong to.
    pub(crate) fn engine(&self) -> &Arc<EngineInner> {
        &self.engine
    }

    /// Bytes held by the document's arena.
    pub fn allocated_bytes(&self) -> usize {
        self.bytes
    }

    /// Release the unused part of the document's arena, for documents kept for a long time.
    ///
    /// The arena grows by doubling, so up to about 45 % of a large document's
    /// [`allocated_bytes`](Self::allocated_bytes) can be an unused tail. This copies the
    /// document once into a buffer of its exact size and frees the old one, when the tail is
    /// larger than 1 MiB and a quarter of the used size. It returns whether it copied. The copy
    /// costs about half a parse and briefly needs both buffers, so it is not done by
    /// [`Engine::parse_json`](crate::Engine::parse_json) itself.
    ///
    /// ```
    /// use jsonata2rust::{Engine, Scratch};
    /// let engine = Engine::new();
    /// let mut doc = engine.parse_json(r#"{"a": [1, 2, 3]}"#).unwrap();
    /// assert!(!doc.shrink_to_fit()); // small documents are left as they are
    /// let e = engine.compile("a[1]").unwrap();
    /// assert_eq!(e.evaluate(&doc, &mut Scratch::new()).unwrap().to_json_string().unwrap(), "2");
    /// ```
    pub fn shrink_to_fit(&mut self) -> bool {
        let tail = self.bump.chunk_capacity();
        let used = self.bump.allocated_bytes() - tail;
        if tail <= COMPACT_MIN_SLACK.max(used / 4) {
            return false;
        }
        let compact = Bump::with_capacity(used + 4096);
        let copied = copy_into(self.root(), &compact);
        // SAFETY: `copied` only references `compact`'s heap chunks (which stay put when the
        // `Bump` is moved into `self`) and engine shapes kept alive by `self.engine`, as in
        // `parse`. `&mut self` proves that no value borrowed from the old root is still alive
        // (every `root()` reborrow is tied to a borrow of `self`), so the old arena can be freed.
        let copied: Value<'static> = unsafe { std::mem::transmute::<Value<'_>, Value<'static>>(copied) };
        self.root = MaybeUninit::new(copied);
        self.bump = compact;
        self.bytes = self.bump.allocated_bytes();
        true
    }
}

impl std::fmt::Debug for Document {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // never the content: documents hold tenant data and can be large
        let kind = match self.root() {
            Value::Object(_) => "object",
            Value::Array(_) => "array",
            Value::String(_) => "string",
            Value::Number(_) => "number",
            Value::Bool(_) => "boolean",
            Value::Null => "null",
            _ => "other",
        };
        f.debug_struct("Document")
            .field("bytes", &self.bytes)
            .field("engine_id", &self.engine.id())
            .field("root_type", &kind)
            .finish()
    }
}

/// `Document::shrink_to_fit` copies when the arena's free tail exceeds this (and a quarter of what
/// it uses).
const COMPACT_MIN_SLACK: usize = 1 << 20;

/// Deep copy of a parsed document value into `b` (strings, arrays, objects; shapes are shared).
fn copy_into<'n>(v: Value<'_>, b: &'n Bump) -> Value<'n> {
    match v {
        Value::Undefined => Value::Undefined,
        Value::Null => Value::Null,
        Value::Bool(x) => Value::Bool(x),
        Value::Number(x) => Value::Number(x),
        Value::String(s) => Value::String(b.alloc(StrBox::new(b.alloc_str(s.as_str())))),
        Value::Array(a) => {
            let items = b.alloc_slice_fill_copy(a.items.len(), Value::Undefined);
            for (d, x) in items.iter_mut().zip(a.items) {
                *d = copy_into(*x, b);
            }
            Value::Array(b.alloc(ArrayData { flags: a.flags, items }))
        }
        Value::Object(o) => {
            let values = b.alloc_slice_fill_copy(o.values.len(), Value::Undefined);
            for (d, x) in values.iter_mut().zip(o.values) {
                *d = copy_into(*x, b);
            }
            let dict = o.dict.map(|d| {
                let keys = b.alloc_slice_fill_copy(d.keys.len(), "");
                for (dk, k) in keys.iter_mut().zip(d.keys) {
                    *dk = b.alloc_str(k);
                }
                let keys: &'n [&'n str] = keys;
                &*b.alloc(DictKeys { keys, index: b.alloc_slice_copy(d.index), seed: d.seed })
            });
            // SAFETY: shapes are owned by the engine, which the `Document` keeps alive (see the
            // lifetime extension in `Document::parse`); only the lifetime is changed.
            let shape: &'n Shape = unsafe { &*(o.shape as *const Shape) };
            Value::Object(b.alloc(ObjectData { shape, values, dict }))
        }
        // never produced by the JSON parser
        other => unreachable!("not a JSON value: {}", other.type_name()),
    }
}

fn json_err(msg: &str, pos: usize) -> Box<JsonataError> {
    let mut e = crate::runtime::err("J0001", &format!("Invalid JSON: {msg}"));
    e.position = pos;
    e
}

/// JSON parser. Two unrelated lifetimes: `'s` for the input text and the key scratch, `'b` for
/// the document's bump and engine. Values are `Value<'b>`, so the compiler proves that no
/// reference into the input reaches a value (keys borrowed from the input are only read by
/// `make_object`, which copies what it keeps).
struct Parser<'s, 'b> {
    s: &'s str,
    b: &'s [u8],
    /// Scratch for object keys with escapes (dropped after the parse).
    keys: &'s Bump,
    pos: usize,
    bump: &'b Bump,
    engine: &'b EngineInner,
    /// Stack of array items under construction.
    vals: Vec<Value<'b>>,
    /// Stack of object entries under construction.
    pairs: Vec<(&'s str, Value<'b>)>,
    /// Scratch for strings with escapes.
    tmp: String,
}

/// Where a scanned string literal is.
enum Scanned {
    /// `text[start..end]` of the input (no escapes)
    Input(usize, usize),
    /// decoded into `Parser::tmp`
    Tmp,
}

impl<'s, 'b> Parser<'s, 'b> {
    fn fail<T>(&self, msg: &str) -> Result<T> {
        // line/column for a friendlier message
        let upto = &self.b[..self.pos.min(self.b.len())];
        let line = upto.iter().filter(|&&c| c == b'\n').count() + 1;
        let col = upto.iter().rev().take_while(|&&c| c != b'\n').count() + 1;
        Err(json_err(&format!("{msg} at line {line} column {col}"), self.pos))
    }

    #[inline]
    fn skip_ws(&mut self) {
        while self.pos < self.b.len() && matches!(self.b[self.pos], b' ' | b'\n' | b'\r' | b'\t') {
            self.pos += 1;
        }
    }

    fn parse_document(&mut self) -> Result<Value<'b>> {
        self.skip_ws();
        if self.pos >= self.b.len() {
            return self.fail("unexpected end of input");
        }
        let v = self.value(0)?;
        self.skip_ws();
        if self.pos != self.b.len() {
            return self.fail("trailing characters after JSON value");
        }
        Ok(v)
    }

    fn value(&mut self, depth: usize) -> Result<Value<'b>> {
        self.skip_ws();
        let c = match self.b.get(self.pos) {
            Some(&c) => c,
            None => return self.fail("unexpected end of input"),
        };
        match c {
            b'"' => {
                let s: &'b str = match self.scan_string()? {
                    Scanned::Input(a, z) => self.bump.alloc_str(&self.s[a..z]),
                    Scanned::Tmp => self.bump.alloc_str(&self.tmp),
                };
                Ok(Value::String(self.bump.alloc(StrBox::new(s))))
            }
            b'{' => self.object(depth),
            b'[' => self.array(depth),
            b't' => self.literal(b"true", Value::Bool(true)),
            b'f' => self.literal(b"false", Value::Bool(false)),
            b'n' => self.literal(b"null", Value::Null),
            b'-' | b'0'..=b'9' => self.number(),
            _ => self.fail("unexpected character"),
        }
    }

    fn literal(&mut self, word: &[u8], v: Value<'b>) -> Result<Value<'b>> {
        if self.b[self.pos..].starts_with(word) {
            self.pos += word.len();
            Ok(v)
        } else {
            self.fail("invalid literal")
        }
    }

    fn array(&mut self, depth: usize) -> Result<Value<'b>> {
        if depth >= MAX_DEPTH {
            return self.fail("nesting too deep");
        }
        self.pos += 1; // [
        let base = self.vals.len();
        self.skip_ws();
        if self.b.get(self.pos) == Some(&b']') {
            self.pos += 1;
        } else {
            loop {
                let v = self.value(depth + 1)?;
                self.vals.push(v);
                self.skip_ws();
                match self.b.get(self.pos) {
                    Some(b',') => self.pos += 1,
                    Some(b']') => {
                        self.pos += 1;
                        break;
                    }
                    Some(_) => return self.fail("expected ',' or ']'"),
                    None => return self.fail("unexpected end of input in array"),
                }
            }
        }
        let items: &'b [Value<'b>] = self.bump.alloc_slice_copy(&self.vals[base..]);
        self.vals.truncate(base);
        Ok(Value::Array(self.bump.alloc(ArrayData { flags: 0, items })))
    }

    fn object(&mut self, depth: usize) -> Result<Value<'b>> {
        if depth >= MAX_DEPTH {
            return self.fail("nesting too deep");
        }
        self.pos += 1; // {
        let base = self.pairs.len();
        self.skip_ws();
        if self.b.get(self.pos) == Some(&b'}') {
            self.pos += 1;
        } else {
            loop {
                self.skip_ws();
                if self.b.get(self.pos) != Some(&b'"') {
                    return self.fail("expected string key");
                }
                // keys only need to live until the object is built (`make_object` copies what
                // it keeps), so they borrow the input or the key scratch
                let k: &'s str = match self.scan_string()? {
                    Scanned::Input(a, z) => &self.s[a..z],
                    Scanned::Tmp => self.keys.alloc_str(&self.tmp),
                };
                self.skip_ws();
                if self.b.get(self.pos) != Some(&b':') {
                    return self.fail("expected ':'");
                }
                self.pos += 1;
                let v = self.value(depth + 1)?;
                self.pairs.push((k, v));
                self.skip_ws();
                match self.b.get(self.pos) {
                    Some(b',') => self.pos += 1,
                    Some(b'}') => {
                        self.pos += 1;
                        break;
                    }
                    Some(_) => return self.fail("expected ',' or '}'"),
                    None => return self.fail("unexpected end of input in object"),
                }
            }
        }
        let obj = make_object(self.bump, self.engine, &self.pairs[base..], false, false);
        self.pairs.truncate(base);
        Ok(obj)
    }

    /// Scan a string literal starting at `"`: an escape-free literal is a range of the input,
    /// one with escapes is decoded into `self.tmp`. Inlined into its two callers (keys and
    /// values) so the result stays in registers.
    #[inline(always)]
    fn scan_string(&mut self) -> Result<Scanned> {
        self.pos += 1; // opening quote
        let start = self.pos;
        // Fast path: no escapes.
        let mut i = start;
        while i < self.b.len() {
            let c = self.b[i];
            if c == b'"' {
                self.pos = i + 1;
                return Ok(Scanned::Input(start, i));
            }
            if c == b'\\' || c < 0x20 {
                break;
            }
            i += 1;
        }
        self.scan_escaped(start, i)
    }

    /// Rest of [`scan_string`](Self::scan_string) from the first byte the fast path does not
    /// handle (`i`): an escape, a control character or the end of the input.
    #[cold]
    #[inline(never)]
    fn scan_escaped(&mut self, start: usize, i: usize) -> Result<Scanned> {
        if i >= self.b.len() {
            self.pos = i;
            return self.fail("unterminated string");
        }
        if self.b[i] < 0x20 {
            self.pos = i;
            return self.fail("control character in string");
        }
        let mut tmp = std::mem::take(&mut self.tmp);
        tmp.clear();
        tmp.push_str(&self.s[start..i]);
        let r = self.string_slow(&mut tmp, i);
        self.tmp = tmp;
        r.map(|()| Scanned::Tmp)
    }

    fn hex4(&mut self) -> Result<u32> {
        if self.pos + 4 > self.b.len() {
            return self.fail("truncated \\u escape");
        }
        let mut v = 0u32;
        for k in 0..4 {
            let d = match self.b[self.pos + k] {
                c @ b'0'..=b'9' => c - b'0',
                c @ b'a'..=b'f' => c - b'a' + 10,
                c @ b'A'..=b'F' => c - b'A' + 10,
                _ => {
                    self.pos += k;
                    return self.fail("invalid \\u escape");
                }
            };
            v = v * 16 + d as u32;
        }
        self.pos += 4;
        Ok(v)
    }

    fn string_slow(&mut self, out: &mut String, mut i: usize) -> Result<()> {
        // `i` points at the first backslash.
        loop {
            // copy plain run
            let run_start = i;
            while i < self.b.len() && self.b[i] != b'"' && self.b[i] != b'\\' && self.b[i] >= 0x20 {
                i += 1;
            }
            out.push_str(&self.s[run_start..i]);
            match self.b.get(i) {
                None => {
                    self.pos = i;
                    return self.fail("unterminated string");
                }
                Some(b'"') => {
                    self.pos = i + 1;
                    return Ok(());
                }
                Some(&c) if c < 0x20 => {
                    self.pos = i;
                    return self.fail("control character in string");
                }
                Some(_) => {
                    // backslash escape
                    i += 1;
                    let e = match self.b.get(i) {
                        Some(&e) => e,
                        None => {
                            self.pos = i;
                            return self.fail("unterminated string");
                        }
                    };
                    i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            self.pos = i;
                            let hi = self.hex4()?;
                            i = self.pos;
                            let ch = if (0xD800..0xDC00).contains(&hi) {
                                // high surrogate: needs a following \uDC00..DFFF
                                if self.b.get(i) == Some(&b'\\') && self.b.get(i + 1) == Some(&b'u') {
                                    self.pos = i + 2;
                                    let lo = self.hex4()?;
                                    if (0xDC00..0xE000).contains(&lo) {
                                        i = self.pos;
                                        char::from_u32(0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00))
                                    } else {
                                        // lone high surrogate; the second escape is re-read
                                        None
                                    }
                                } else {
                                    None
                                }
                            } else if (0xDC00..0xE000).contains(&hi) {
                                None
                            } else {
                                char::from_u32(hi)
                            };
                            // Lone surrogates cannot be represented in UTF-8: U+FFFD.
                            out.push(ch.unwrap_or('\u{FFFD}'));
                        }
                        _ => {
                            self.pos = i - 1;
                            return self.fail("invalid escape");
                        }
                    }
                }
            }
        }
    }

    fn number(&mut self) -> Result<Value<'b>> {
        let start = self.pos;
        let b = self.b;
        let mut i = start;
        let neg = b[i] == b'-';
        if neg {
            i += 1;
        }
        let int_start = i;
        match b.get(i) {
            Some(b'0') => i += 1,
            Some(b'1'..=b'9') => {
                while matches!(b.get(i), Some(b'0'..=b'9')) {
                    i += 1;
                }
            }
            _ => {
                self.pos = i;
                return self.fail("invalid number");
            }
        }
        let int_end = i;
        let mut simple = true;
        if b.get(i) == Some(&b'.') {
            simple = false;
            i += 1;
            let f = i;
            while matches!(b.get(i), Some(b'0'..=b'9')) {
                i += 1;
            }
            if i == f {
                self.pos = i;
                return self.fail("invalid number: digits expected after '.'");
            }
        }
        if matches!(b.get(i), Some(b'e') | Some(b'E')) {
            simple = false;
            i += 1;
            if matches!(b.get(i), Some(b'+') | Some(b'-')) {
                i += 1;
            }
            let f = i;
            while matches!(b.get(i), Some(b'0'..=b'9')) {
                i += 1;
            }
            if i == f {
                self.pos = i;
                return self.fail("invalid number: exponent digits expected");
            }
        }
        self.pos = i;
        if simple && int_end - int_start <= 15 {
            let mut n: u64 = 0;
            for &d in &b[int_start..int_end] {
                n = n * 10 + (d - b'0') as u64;
            }
            let f = n as f64;
            return Ok(Value::Number(if neg { -f } else { f }));
        }
        // Out-of-range values become +/-Infinity, as JS `JSON.parse` does.
        match self.s[start..i].parse::<f64>() {
            Ok(f) => Ok(Value::Number(f)),
            Err(_) => self.fail("invalid number"),
        }
    }
}
