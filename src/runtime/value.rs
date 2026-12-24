//! The value model (SPEC D1, D17).
//!
//! `Value<'a>` is a 16-byte `Copy` tagged union of inline scalars and thin references into an
//! arena (or into a [`Document`](crate::runtime::document::Document), or into a caller's
//! `serde_json::Value`). Everything here is safe Rust; the only lifetime tricks live in
//! `shape.rs` and `document.rs`.
//!
//! `Value<'a>` is **covariant** in `'a` (function pointers inside [`FuncData`] are higher-ranked
//! and never mention `'a`), so values from a long-lived `Document` can be freely mixed with
//! values from a short-lived `Scratch`.

use std::any::Any;
use std::sync::atomic::{AtomicU8, Ordering};

use crate::error::Result;
use crate::runtime::arena::Arena;
use crate::runtime::ctx::Ctx;
use crate::runtime::shape::{hash_str_seeded, FieldCache, Shape, Symbol};

/// Array header flags (jsonata's `sequence`, `keepSingleton`, `cons`).
pub mod flags {
    /// Result of path navigation; subject to flattening and singleton collapse.
    pub const SEQUENCE: u8 = 1;
    /// `[]` suffix: never collapse a one-element sequence to its item.
    pub const KEEP_SINGLETON: u8 = 2;
    /// Produced by an array constructor `[...]`; must not be flattened into an enclosing sequence.
    pub const CONS: u8 = 4;
    /// Tuple stream (jsonata `tupleStream`): items are tuple objects (`@` plus bound variables).
    /// Used only inside path evaluation; never collapsed.
    pub const TUPLE: u8 = 8;
    /// Root input array wrapped in a singleton sequence (jsonata `outerWrapper`).
    pub const OUTER: u8 = 16;
}

// ---------------------------------------------------------------------------------------------
// Heap-side data structures
// ---------------------------------------------------------------------------------------------

/// String header: points at UTF-8 bytes that live in the arena, in a `Document`, or in a
/// caller-owned `serde_json` tree. The is-ASCII flag is eager for native strings and lazy
/// (computed on first use) for foreign ones.
#[repr(C)]
pub struct StrBox<'a> {
    s: &'a str,
    /// 0 = unknown, 1 = ASCII, 2 = not ASCII.
    ascii: AtomicU8,
}

impl<'a> StrBox<'a> {
    /// Header with the ASCII flag still unknown (lazy).
    pub fn new_lazy(s: &'a str) -> Self {
        StrBox { s, ascii: AtomicU8::new(0) }
    }
    /// Header with the ASCII flag computed now.
    pub fn new(s: &'a str) -> Self {
        let a = if s.is_ascii() { 1 } else { 2 };
        StrBox { s, ascii: AtomicU8::new(a) }
    }
    #[inline]
    pub fn as_str(&self) -> &'a str {
        self.s
    }
    /// Length in bytes.
    #[inline]
    pub fn byte_len(&self) -> usize {
        self.s.len()
    }
    #[inline]
    pub fn is_ascii(&self) -> bool {
        match self.ascii.load(Ordering::Relaxed) {
            1 => true,
            2 => false,
            _ => {
                let a = self.s.is_ascii();
                self.ascii.store(if a { 1 } else { 2 }, Ordering::Relaxed);
                a
            }
        }
    }
    /// Length in Unicode code points (what `$length` counts). O(1) for ASCII.
    #[inline]
    pub fn char_len(&self) -> usize {
        if self.is_ascii() {
            self.s.len()
        } else {
            self.s.chars().count()
        }
    }
}

/// Array header: flags plus the item slice.
///
/// The fields are crate-private so that every array is built through [`Arena`];
/// read them with [`ArrayData::flags`] and [`ArrayData::items`].
#[repr(C)]
pub struct ArrayData<'a> {
    pub(crate) flags: u8,
    pub(crate) items: &'a [Value<'a>],
}

impl<'a> ArrayData<'a> {
    /// Header flags ([`flags`]).
    #[inline]
    pub fn flags(&self) -> u8 {
        self.flags
    }
    /// The items.
    #[inline]
    pub fn items(&self) -> &'a [Value<'a>] {
        self.items
    }
}

/// Open-addressed key index for dictionary-mode objects (D3 fallback). Built only by the arena
/// (load factor at most 1/2, so a probe always meets an empty bucket); the hash is seeded per
/// engine so that colliding keys cannot be precomputed.
pub struct DictKeys<'a> {
    /// Keys in insertion order (slot `i` of the object's value slice).
    pub(crate) keys: &'a [&'a str],
    /// Power-of-two table of slots; `u32::MAX` marks an empty bucket.
    pub(crate) index: &'a [u32],
    /// Hash seed of the engine that built the index.
    pub(crate) seed: u64,
}

impl<'a> DictKeys<'a> {
    pub const EMPTY: u32 = u32::MAX;

    /// Keys in insertion order.
    #[inline]
    pub fn keys(&self) -> &'a [&'a str] {
        self.keys
    }

    /// Slot of `key`, if present.
    #[inline]
    pub fn find(&self, key: &str) -> Option<usize> {
        if self.index.is_empty() {
            return None;
        }
        let mask = self.index.len() - 1;
        let mut i = (hash_str_seeded(self.seed, key) as usize) & mask;
        // bounded by the table size even if the index had no empty bucket
        for _ in 0..self.index.len() {
            let slot = self.index[i];
            if slot == Self::EMPTY {
                return None;
            }
            if self.keys.get(slot as usize) == Some(&key) {
                return Some(slot as usize);
            }
            i = (i + 1) & mask;
        }
        None
    }
}

/// Object header: shape (ordered keys) plus the value slice, slot `i` holding key `i`.
/// Dictionary-mode objects carry the dictionary pseudo-shape and a per-object [`DictKeys`].
///
/// The fields are crate-private so that every object is built through [`Arena`], which keeps
/// `values.len() == shape.len()` and a well-formed dictionary index.
#[repr(C)]
pub struct ObjectData<'a> {
    pub(crate) shape: &'a Shape,
    pub(crate) values: &'a [Value<'a>],
    pub(crate) dict: Option<&'a DictKeys<'a>>,
}

impl<'a> ObjectData<'a> {
    /// The shape (the dictionary pseudo-shape for dictionary-mode objects).
    #[inline]
    pub fn shape(&self) -> &'a Shape {
        self.shape
    }
    /// Values in key order.
    #[inline]
    pub fn values(&self) -> &'a [Value<'a>] {
        self.values
    }
    /// Key index of a dictionary-mode object.
    #[inline]
    pub fn dict(&self) -> Option<&'a DictKeys<'a>> {
        self.dict
    }
    #[inline]
    pub fn len(&self) -> usize {
        self.values.len()
    }
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
    #[inline]
    pub fn key_at(&self, slot: usize) -> &'a str {
        match self.dict {
            Some(d) => d.keys[slot],
            None => {
                let sh: &'a Shape = self.shape;
                &sh.names()[slot]
            }
        }
    }
    /// Value for a key given by name (slow path; no symbol needed).
    #[inline]
    pub fn get_name(&self, key: &str) -> Option<Value<'a>> {
        let slot = match self.dict {
            Some(d) => d.find(key),
            None => self.shape.lookup_name(key),
        }?;
        Some(self.values[slot])
    }
    /// Value for an interned key; `name` is the key's text, used for dictionary objects.
    #[inline]
    pub fn get_sym(&self, sym: Symbol, name: &str) -> Option<Value<'a>> {
        match self.dict {
            Some(d) => d.find(name).map(|s| self.values[s]),
            None => self.shape.lookup(sym).map(|s| self.values[s]),
        }
    }
    /// `(key, value)` pairs in insertion order.
    pub fn iter(&self) -> impl Iterator<Item = (&'a str, Value<'a>)> + '_ {
        (0..self.values.len()).map(move |i| (self.key_at(i), self.values[i]))
    }
}

/// Native built-in function entry (usually a `static`).
pub struct NativeFn {
    pub name: &'static str,
    pub min_args: u8,
    /// `u8::MAX` means variadic.
    pub max_args: u8,
    pub call: NativeFnPtr,
}

impl std::fmt::Debug for NativeFn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "NativeFn({})", self.name)
    }
}

/// Signature of a native builtin: `(ctx, args) -> value`. Higher-ranked so that `Value` stays
/// covariant.
pub type NativeFnPtr = for<'x> fn(&mut Ctx<'x>, &[Value<'x>]) -> Result<Value<'x>>;

/// Entry point of a compiled lambda: receives its own record (for `captured`/`code`).
pub type LambdaFnPtr = for<'x> fn(&LambdaData<'x>, &mut Ctx<'x>, &[Value<'x>]) -> Result<Value<'x>>;

/// Lambda closure record, filled in by the compiler. The fields are crate-private: the compiled
/// entry point trusts `code` and `captured` to be the ones it was built with.
pub struct LambdaData<'a> {
    /// Opaque compiled body, owned by the `Expression` (outlives any evaluation).
    pub(crate) code: &'a (dyn Any + Send + Sync),
    /// Entry point, called as `(call)(&record, ctx, args)`.
    pub(crate) call: LambdaFnPtr,
    /// Captured values (including the captured context item, if the compiler wants it).
    pub(crate) captured: &'a [Value<'a>],
    pub(crate) arity: u16,
}

impl LambdaData<'_> {
    /// Number of declared parameters.
    #[inline]
    pub fn arity(&self) -> u16 {
        self.arity
    }
}

/// Function values. Opaque to the value layer except for identity; the compiler owns the
/// calling convention (see [`Ctx::call`]).
#[non_exhaustive]
pub enum FuncData<'a> {
    Native(&'static NativeFn),
    Lambda(LambdaData<'a>),
    /// Partial application: `args[i]` equal to `lambda::hole()` marks a `?` placeholder (any other
    /// value, `Undefined` included, is bound).
    Partial {
        target: Value<'a>,
        args: &'a [Value<'a>],
    },
}

/// Compiled regular expression (JSONata regex literal). Owned by the `Expression` / engine, or
/// leaked into the arena by the caller; values only hold a reference. The regex engine behind it
/// is an implementation detail: callers see the JSONata source and flags, and match through the
/// built-in functions (`$match`, `$replace`, `$split`, `$contains`).
pub struct RegexData {
    pub(crate) source: Box<str>,
    pub(crate) flags: Box<str>,
    pub(crate) matcher: Matcher,
}

/// The compiled pattern: linear-time `regex` when the pattern allows, otherwise `fancy-regex`.
pub(crate) enum Matcher {
    Std(regex::Regex),
    Fancy(fancy_regex::Regex),
}

impl RegexData {
    /// Compile a JavaScript regular expression as a JSONata regex literal does (`/source/flags`):
    /// the pattern is translated to JS semantics (ASCII `\d`, `\w`, `\b`, ...) first.
    pub fn from_js(source: &str, flags: &str) -> std::result::Result<RegexData, String> {
        crate::runtime::builtins::string::compile_regex(source, flags)
    }

    /// Compile an already translated (Rust-syntax) pattern (`flags` may contain `i`, `m`, `s`,
    /// `g`, `u`, `y`). Linear-time `regex` is used when the pattern allows, otherwise
    /// `fancy-regex`. Crate-private: callers use [`RegexData::from_js`].
    pub(crate) fn new(source: &str, flags: &str) -> std::result::Result<RegexData, String> {
        const REGEX_SIZE_LIMIT: usize = 1 << 20;
        const REGEX_DFA_SIZE_LIMIT: usize = 256 << 10;
        let mut prefix = String::new();
        for f in flags.chars() {
            match f {
                'i' | 'm' | 's' => prefix.push(f),
                'g' | 'u' | 'y' | 'd' => {}
                other => return Err(format!("unsupported regex flag '{other}'")),
            }
        }
        let full = if prefix.is_empty() { source.to_owned() } else { format!("(?{prefix}){source}") };
        // `regex`: with `m`, CRLF mode (`R`) makes `^`/`$` see `\r` as a line terminator as
        // well, closer to JS (`fancy-regex` has no `R`; the JS translation spells its line
        // anchors with look-around instead)
        let std_full = if prefix.contains('m') { format!("(?{prefix}R){source}") } else { full.clone() };
        // memory per regex is bounded: the compiled program, and the lazy-DFA
        // cache that each thread running the regex grows and keeps while the expression lives
        let matcher = match regex::RegexBuilder::new(&std_full)
            .size_limit(REGEX_SIZE_LIMIT)
            .dfa_size_limit(REGEX_DFA_SIZE_LIMIT)
            .build()
        {
            Ok(r) => Matcher::Std(r),
            Err(std_err) => Matcher::Fancy(
                fancy_regex::RegexBuilder::new(&full)
                    .delegate_size_limit(REGEX_SIZE_LIMIT)
                    .delegate_dfa_size_limit(REGEX_DFA_SIZE_LIMIT)
                    .build()
                    .map_err(|e| match std_err {
                        // the fancy fallback hides the cause ("error building NFA"); the linear
                        // engine's error names the size limit
                        regex::Error::CompiledTooBig(n) => {
                            format!("compiled regex exceeds the size limit of {n} bytes")
                        }
                        _ => e.to_string(),
                    })?,
            ),
        };
        Ok(RegexData { source: source.into(), flags: flags.into(), matcher })
    }
    /// The pattern as written in the expression (or given to [`RegexData::from_js`]).
    pub fn source(&self) -> &str {
        &self.source
    }

    /// The flags as written (`i`, `m`, `g`, ...).
    pub fn flags(&self) -> &str {
        &self.flags
    }

    /// Whether the pattern matches somewhere in `s` (as `$contains(s, regex)`); a search that
    /// exceeds the backtracking limit is error `U1001`.
    pub fn is_match(&self, s: &str) -> crate::error::Result<bool> {
        Ok(crate::runtime::builtins::string::regex_exec(self, s, 0)?.is_some())
    }

    pub fn is_global(&self) -> bool {
        self.flags.contains('g')
    }
}

// ---------------------------------------------------------------------------------------------
// Value
// ---------------------------------------------------------------------------------------------

/// Tag byte of each [`Value`] variant. The discriminants of `Value` are these constants, so the
/// numbering does not depend on cargo features, and generated code (the Cranelift back end)
/// reads the same numbers.
pub(crate) mod tag {
    pub const UNDEFINED: u8 = 0;
    pub const NULL: u8 = 1;
    pub const BOOL: u8 = 2;
    pub const NUMBER: u8 = 3;
    pub const STRING: u8 = 4;
    pub const ARRAY: u8 = 5;
    pub const OBJECT: u8 = 6;
    pub const FUNCTION: u8 = 7;
    pub const REGEX: u8 = 8;
    #[allow(dead_code)]
    pub const FOREIGN_OBJECT: u8 = 9;
    #[allow(dead_code)]
    pub const FOREIGN_ARRAY: u8 = 10;
}

/// A JSONata value. 16 bytes, `Copy`.
///
/// `'a` is the lifetime of the storage the value points into. For a result of
/// [`Expression::evaluate`](crate::Expression::evaluate) and its siblings that is the expression
/// (its constants and compiled code), the input and the [`Scratch`](crate::Scratch) together; see
/// [Result lifetimes](crate::Expression#result-lifetimes). `to_json_string`, `write_json` and
/// `to_serde` produce data that borrows nothing.
///
/// `repr(u8)` fixes the layout (tag byte first, payload at offset 8, `Bool` at offset 1) so the
/// optional Cranelift back end can read values directly. The tags are explicit and the same with
/// and without the `serde_json` feature.
///
/// The enum is `#[non_exhaustive]`: the `Foreign*` variants exist only with the `serde_json`
/// feature, which another crate in the build can switch on (cargo unifies features), so a
/// `match` outside this crate needs a `_` arm. Prefer the accessors (`as_f64`, `as_str`,
/// `array_iter`, `object_iter`, ...), which work on both input kinds.
#[derive(Clone, Copy)]
#[repr(u8)]
#[non_exhaustive]
pub enum Value<'a> {
    Undefined = tag::UNDEFINED,
    Null = tag::NULL,
    Bool(bool) = tag::BOOL,
    Number(f64) = tag::NUMBER,
    String(&'a StrBox<'a>) = tag::STRING,
    Array(&'a ArrayData<'a>) = tag::ARRAY,
    Object(&'a ObjectData<'a>) = tag::OBJECT,
    Function(&'a FuncData<'a>) = tag::FUNCTION,
    Regex(&'a RegexData) = tag::REGEX,
    /// Borrowed node of a caller-owned `serde_json` tree (D17).
    #[cfg(feature = "serde_json")]
    ForeignObject(&'a serde_json::Map<String, serde_json::Value>) = tag::FOREIGN_OBJECT,
    #[cfg(feature = "serde_json")]
    ForeignArray(&'a Vec<serde_json::Value>) = tag::FOREIGN_ARRAY,
}

// ---- kind-normalising views (internal) -------------------------------------------------------

/// One element read from a native or foreign container.
#[derive(Clone, Copy)]
pub(crate) enum Elem<'a> {
    V(Value<'a>),
    #[cfg(feature = "serde_json")]
    S(&'a serde_json::Value),
}

#[derive(Clone, Copy)]
pub(crate) enum ArrSrc<'a> {
    N(&'a [Value<'a>]),
    #[cfg(feature = "serde_json")]
    F(&'a [serde_json::Value]),
}

#[derive(Clone, Copy)]
pub(crate) enum ObjSrc<'a> {
    N(&'a ObjectData<'a>),
    #[cfg(feature = "serde_json")]
    F(&'a serde_json::Map<String, serde_json::Value>),
}

/// Input-kind-independent read-only view of a value.
#[derive(Clone, Copy)]
pub(crate) enum View<'a> {
    Undefined,
    Null,
    Bool(bool),
    Num(f64),
    Str(&'a str),
    Arr(ArrSrc<'a>),
    Obj(ObjSrc<'a>),
    /// Function or regex (identity only).
    Func(Value<'a>),
}

pub(crate) enum ArrElems<'a> {
    N(std::slice::Iter<'a, Value<'a>>),
    #[cfg(feature = "serde_json")]
    F(std::slice::Iter<'a, serde_json::Value>),
}
impl<'a> Iterator for ArrElems<'a> {
    type Item = Elem<'a>;
    #[inline]
    fn next(&mut self) -> Option<Elem<'a>> {
        match self {
            ArrElems::N(i) => i.next().map(|v| Elem::V(*v)),
            #[cfg(feature = "serde_json")]
            ArrElems::F(i) => i.next().map(Elem::S),
        }
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        match self {
            ArrElems::N(i) => i.size_hint(),
            #[cfg(feature = "serde_json")]
            ArrElems::F(i) => i.size_hint(),
        }
    }
}

pub(crate) enum ObjElems<'a> {
    Empty,
    N {
        o: &'a ObjectData<'a>,
        i: usize,
    },
    #[cfg(feature = "serde_json")]
    F(serde_json::map::Iter<'a>),
}
impl<'a> Iterator for ObjElems<'a> {
    type Item = (&'a str, Elem<'a>);
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            ObjElems::Empty => None,
            ObjElems::N { o, i } => {
                if *i < o.values.len() {
                    let r = (o.key_at(*i), Elem::V(o.values[*i]));
                    *i += 1;
                    Some(r)
                } else {
                    None
                }
            }
            #[cfg(feature = "serde_json")]
            ObjElems::F(it) => it.next().map(|(k, v)| (k.as_str(), Elem::S(v))),
        }
    }
}

impl<'a> ArrSrc<'a> {
    pub(crate) fn len(self) -> usize {
        match self {
            ArrSrc::N(s) => s.len(),
            #[cfg(feature = "serde_json")]
            ArrSrc::F(s) => s.len(),
        }
    }
    pub(crate) fn get(self, i: usize) -> Option<Elem<'a>> {
        match self {
            ArrSrc::N(s) => s.get(i).map(|v| Elem::V(*v)),
            #[cfg(feature = "serde_json")]
            ArrSrc::F(s) => s.get(i).map(Elem::S),
        }
    }
    pub(crate) fn iter(self) -> ArrElems<'a> {
        match self {
            ArrSrc::N(s) => ArrElems::N(s.iter()),
            #[cfg(feature = "serde_json")]
            ArrSrc::F(s) => ArrElems::F(s.iter()),
        }
    }
}

impl<'a> ObjSrc<'a> {
    pub(crate) fn len(self) -> usize {
        match self {
            ObjSrc::N(o) => o.len(),
            #[cfg(feature = "serde_json")]
            ObjSrc::F(m) => m.len(),
        }
    }
    pub(crate) fn get(self, key: &str) -> Option<Elem<'a>> {
        match self {
            ObjSrc::N(o) => o.get_name(key).map(Elem::V),
            #[cfg(feature = "serde_json")]
            ObjSrc::F(m) => m.get(key).map(Elem::S),
        }
    }
    pub(crate) fn iter(self) -> ObjElems<'a> {
        match self {
            ObjSrc::N(o) => ObjElems::N { o, i: 0 },
            #[cfg(feature = "serde_json")]
            ObjSrc::F(m) => ObjElems::F(m.iter()),
        }
    }
}

impl<'a> Elem<'a> {
    pub(crate) fn view(self) -> View<'a> {
        match self {
            Elem::V(v) => v.view(),
            #[cfg(feature = "serde_json")]
            Elem::S(s) => match s {
                serde_json::Value::Null => View::Null,
                serde_json::Value::Bool(b) => View::Bool(*b),
                serde_json::Value::Number(n) => View::Num(n.as_f64().unwrap_or(f64::NAN)),
                serde_json::Value::String(s) => View::Str(s.as_str()),
                serde_json::Value::Array(a) => View::Arr(ArrSrc::F(a.as_slice())),
                serde_json::Value::Object(m) => View::Obj(ObjSrc::F(m)),
            },
        }
    }
    /// Convert to a `Value`; foreign strings allocate a header (only) in `arena`.
    #[inline]
    pub(crate) fn value(self, arena: &'a Arena) -> Value<'a> {
        #[cfg(not(feature = "serde_json"))]
        let _ = arena;
        match self {
            Elem::V(v) => v,
            #[cfg(feature = "serde_json")]
            Elem::S(s) => Value::from_serde(arena, s),
        }
    }
}

// ---- Value API ---------------------------------------------------------------------------------

impl<'a> Value<'a> {
    // -- classification --
    #[inline]
    pub fn is_undefined(self) -> bool {
        matches!(self, Value::Undefined)
    }
    #[inline]
    pub fn is_null(self) -> bool {
        matches!(self, Value::Null)
    }
    #[inline]
    pub fn is_bool(self) -> bool {
        matches!(self, Value::Bool(_))
    }
    #[inline]
    pub fn is_number(self) -> bool {
        matches!(self, Value::Number(_))
    }
    #[inline]
    pub fn is_string(self) -> bool {
        matches!(self, Value::String(_))
    }
    /// Native or foreign array.
    #[inline]
    pub fn is_array(self) -> bool {
        match self {
            Value::Array(_) => true,
            #[cfg(feature = "serde_json")]
            Value::ForeignArray(_) => true,
            _ => false,
        }
    }
    /// Native or foreign object.
    #[inline]
    pub fn is_object(self) -> bool {
        match self {
            Value::Object(_) => true,
            #[cfg(feature = "serde_json")]
            Value::ForeignObject(_) => true,
            _ => false,
        }
    }
    /// Lambda, builtin or partial application (not regex).
    #[inline]
    pub fn is_function(self) -> bool {
        matches!(self, Value::Function(_))
    }
    #[inline]
    pub fn is_regex(self) -> bool {
        matches!(self, Value::Regex(_))
    }

    // -- scalars --
    #[inline]
    pub fn as_bool(self) -> Option<bool> {
        if let Value::Bool(b) = self {
            Some(b)
        } else {
            None
        }
    }
    #[inline]
    pub fn as_f64(self) -> Option<f64> {
        if let Value::Number(n) = self {
            Some(n)
        } else {
            None
        }
    }
    #[inline]
    pub fn as_str(self) -> Option<&'a str> {
        if let Value::String(s) = self {
            Some(s.as_str())
        } else {
            None
        }
    }
    #[inline]
    pub fn as_str_box(self) -> Option<&'a StrBox<'a>> {
        if let Value::String(s) = self {
            Some(s)
        } else {
            None
        }
    }
    /// Length in code points of a string value (O(1) for ASCII).
    #[inline]
    pub fn str_char_len(self) -> Option<usize> {
        self.as_str_box().map(|s| s.char_len())
    }

    /// JSONata `$type` name.
    pub fn type_name(self) -> &'static str {
        match self {
            Value::Undefined => "undefined",
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Number(_) => "number",
            Value::String(_) => "string",
            Value::Function(_) | Value::Regex(_) => "function",
            _ if self.is_array() => "array",
            _ => "object",
        }
    }

    // -- arrays --
    /// Number of items of an array (0 for non-arrays).
    #[inline]
    pub fn array_len(self) -> usize {
        match self {
            Value::Array(a) => a.items.len(),
            #[cfg(feature = "serde_json")]
            Value::ForeignArray(a) => a.len(),
            _ => 0,
        }
    }
    /// Item `i` (`Undefined` when out of range or not an array).
    #[inline]
    pub fn array_get(self, i: usize, arena: &'a Arena) -> Value<'a> {
        match self {
            Value::Array(a) => a.items.get(i).copied().unwrap_or(Value::Undefined),
            #[cfg(feature = "serde_json")]
            Value::ForeignArray(a) => match a.get(i) {
                Some(v) => Value::from_serde(arena, v),
                None => Value::Undefined,
            },
            _ => {
                let _ = arena;
                Value::Undefined
            }
        }
    }
    /// Native item slice, if this is a native array (fast path for builtins).
    #[inline]
    pub fn array_slice(self) -> Option<&'a [Value<'a>]> {
        if let Value::Array(a) = self {
            Some(a.items)
        } else {
            None
        }
    }
    /// Iterate the items of an array (empty for non-arrays). Foreign scalars are converted as read.
    #[inline]
    pub fn array_iter(self, arena: &'a Arena) -> ArrayIter<'a> {
        let it = match self {
            Value::Array(a) => ArrElems::N(a.items.iter()),
            #[cfg(feature = "serde_json")]
            Value::ForeignArray(a) => ArrElems::F(a.iter()),
            _ => ArrElems::N([].iter()),
        };
        ArrayIter { it, arena }
    }
    /// Array header flags ([`flags`]); 0 for foreign arrays and non-arrays.
    #[inline]
    pub fn array_flags(self) -> u8 {
        if let Value::Array(a) = self {
            a.flags
        } else {
            0
        }
    }
    #[inline]
    pub fn is_sequence(self) -> bool {
        self.array_flags() & flags::SEQUENCE != 0
    }
    #[inline]
    pub fn is_cons(self) -> bool {
        self.array_flags() & flags::CONS != 0
    }
    #[inline]
    pub fn keeps_singleton(self) -> bool {
        self.array_flags() & flags::KEEP_SINGLETON != 0
    }

    // -- objects --
    #[inline]
    pub fn object_len(self) -> usize {
        match self {
            Value::Object(o) => o.len(),
            #[cfg(feature = "serde_json")]
            Value::ForeignObject(m) => m.len(),
            _ => 0,
        }
    }
    /// Field by name (`Undefined` if absent or not an object). Works on both input kinds.
    #[inline]
    pub fn object_get(self, key: &str, arena: &'a Arena) -> Value<'a> {
        match self {
            Value::Object(o) => o.get_name(key).unwrap_or(Value::Undefined),
            #[cfg(feature = "serde_json")]
            Value::ForeignObject(m) => match m.get(key) {
                Some(v) => Value::from_serde(arena, v),
                None => Value::Undefined,
            },
            _ => {
                let _ = arena;
                Value::Undefined
            }
        }
    }
    /// Field by interned symbol. `name` is the symbol's text (used for dictionary-mode and
    /// foreign objects, which are keyed by string).
    #[inline]
    pub fn object_get_sym(self, sym: Symbol, name: &str, arena: &'a Arena) -> Value<'a> {
        match self {
            Value::Object(o) => o.get_sym(sym, name).unwrap_or(Value::Undefined),
            _ => self.object_get(name, arena),
        }
    }
    /// Field read through a monomorphic inline cache (what compiled field-access sites use). The
    /// cache hit is inlined at the call site; everything else is out of line
    /// (`object_get_cached_slow`, which checks the cache again).
    #[inline(always)]
    pub fn object_get_cached(self, cache: &FieldCache, sym: Symbol, name: &str, arena: &'a Arena) -> Value<'a> {
        if let Value::Object(o) = self {
            if o.dict.is_none() {
                if let Some(v) = cache.get(o.shape.id()).and_then(|slot| o.values.get(slot)) {
                    return *v;
                }
            }
        }
        self.object_get_cached_slow(cache, sym, name, arena)
    }

    #[inline(never)]
    fn object_get_cached_slow(self, cache: &FieldCache, sym: Symbol, name: &str, arena: &'a Arena) -> Value<'a> {
        match self {
            Value::Object(o) => {
                if o.dict.is_some() {
                    return o.get_name(name).unwrap_or(Value::Undefined);
                }
                let id = o.shape.id();
                if let Some(slot) = cache.get(id) {
                    if let Some(v) = o.values.get(slot) {
                        return *v;
                    }
                }
                match o.shape.lookup(sym) {
                    Some(slot) => {
                        cache.set(id, slot);
                        o.values[slot]
                    }
                    None => Value::Undefined,
                }
            }
            _ => self.object_get(name, arena),
        }
    }
    /// `(key, value)` pairs in insertion order (empty for non-objects).
    #[inline]
    pub fn object_iter(self, arena: &'a Arena) -> ObjectIter<'a> {
        let it = match self {
            Value::Object(o) => ObjSrc::N(o).iter(),
            #[cfg(feature = "serde_json")]
            Value::ForeignObject(m) => ObjSrc::F(m).iter(),
            _ => ObjElems::Empty,
        };
        ObjectIter { it, arena }
    }

    // -- internal view --
    #[inline]
    pub(crate) fn view(self) -> View<'a> {
        match self {
            Value::Undefined => View::Undefined,
            Value::Null => View::Null,
            Value::Bool(b) => View::Bool(b),
            Value::Number(n) => View::Num(n),
            Value::String(s) => View::Str(s.as_str()),
            Value::Array(a) => View::Arr(ArrSrc::N(a.items)),
            Value::Object(o) => View::Obj(ObjSrc::N(o)),
            Value::Function(_) | Value::Regex(_) => View::Func(self),
            #[cfg(feature = "serde_json")]
            Value::ForeignArray(a) => View::Arr(ArrSrc::F(a.as_slice())),
            #[cfg(feature = "serde_json")]
            Value::ForeignObject(m) => View::Obj(ObjSrc::F(m)),
        }
    }

    // -- semantics --
    /// JSONata `boolean()` cast; `None` for `Undefined` (the cast of undefined is undefined).
    pub fn boolean_cast(self) -> Option<bool> {
        if self.is_undefined() {
            None
        } else {
            Some(truthy_view(self.view()))
        }
    }
    /// Truthiness for conditionals and `and`/`or`/`not` (undefined is false).
    #[inline]
    pub fn truthy(self) -> bool {
        match self {
            Value::Bool(b) => b,
            Value::Undefined | Value::Null => false,
            _ => truthy_view(self.view()),
        }
    }

    /// jsonata `isDeepEqual` (JS `===` on scalars, structural on containers, key order ignored,
    /// identity for functions). `Undefined` equals only `Undefined`.
    ///
    /// Values nested so deeply that the native stack would run out compare as `false` (inside an
    /// evaluation the evaluation then fails with `D1011`); use
    /// [`try_deep_equal`](Self::try_deep_equal) outside an evaluation to get that error instead.
    pub fn deep_equal(self, other: Value<'_>) -> bool {
        view_eq(self.view(), other.view())
    }
    /// [`deep_equal`](Self::deep_equal) that reports `D1011` instead of answering `false` when
    /// the values are nested too deeply for the native stack.
    pub fn try_deep_equal(self, other: Value<'_>) -> Result<bool> {
        let outer = crate::runtime::stack::take();
        let r = view_eq(self.view(), other.view());
        let tripped = crate::runtime::stack::take();
        crate::runtime::stack::restore(outer);
        if tripped {
            return Err(crate::error::JsonataError::with_args("D1011", 0, &[("value", 0.0.into())]).boxed());
        }
        if crate::runtime::budget::was_hit() {
            // called inside an evaluation that ran out of time (it reports D1012 itself)
            return Err(crate::runtime::err("D1012", "Evaluation timeout"));
        }
        Ok(r)
    }
    /// The JSONata `=` operator: false if either side is undefined, else [`deep_equal`](Self::deep_equal).
    #[inline]
    pub fn jsonata_eq(self, other: Value<'_>) -> bool {
        if self.is_undefined() || other.is_undefined() {
            false
        } else {
            self.deep_equal(other)
        }
    }

    // -- sequences --
    /// Tail of jsonata's `evaluate`: a sequence of length 0 becomes `Undefined`, of length 1
    /// collapses to its item unless it keeps its singleton; anything else is returned as is.
    pub fn collapse_sequence(self) -> Value<'a> {
        if let Value::Array(a) = self {
            if a.flags & flags::SEQUENCE != 0 {
                match a.items.len() {
                    0 => return Value::Undefined,
                    1 if a.flags & flags::KEEP_SINGLETON == 0 => return a.items[0],
                    _ => {}
                }
            }
        }
        self
    }
}

#[cfg(feature = "serde_json")]
impl<'a> Value<'a> {
    /// Wrap a caller-owned `serde_json` tree node. Containers are borrowed in place; scalars are
    /// converted; strings allocate a header (only) in `arena`.
    #[inline]
    pub fn from_serde(arena: &'a Arena, v: &'a serde_json::Value) -> Value<'a> {
        match v {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(b) => Value::Bool(*b),
            serde_json::Value::Number(n) => Value::Number(n.as_f64().unwrap_or(f64::NAN)),
            serde_json::Value::String(s) => arena.str_ref(s.as_str()),
            serde_json::Value::Array(a) => Value::ForeignArray(a),
            serde_json::Value::Object(m) => Value::ForeignObject(m),
        }
    }
}

/// Iterator over array items (see [`Value::array_iter`]).
pub struct ArrayIter<'a> {
    it: ArrElems<'a>,
    arena: &'a Arena,
}
impl<'a> Iterator for ArrayIter<'a> {
    type Item = Value<'a>;
    #[inline]
    fn next(&mut self) -> Option<Value<'a>> {
        self.it.next().map(|e| e.value(self.arena))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.it.size_hint()
    }
}
impl<'a> ExactSizeIterator for ArrayIter<'a> {}

/// Iterator over object entries (see [`Value::object_iter`]).
pub struct ObjectIter<'a> {
    it: ObjElems<'a>,
    arena: &'a Arena,
}
impl<'a> Iterator for ObjectIter<'a> {
    type Item = (&'a str, Value<'a>);
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.it.next().map(|(k, e)| (k, e.value(self.arena)))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = match &self.it {
            ObjElems::Empty => 0,
            ObjElems::N { o, i } => o.values.len().saturating_sub(*i),
            #[cfg(feature = "serde_json")]
            ObjElems::F(it) => it.len(),
        };
        (n, Some(n))
    }
}
impl<'a> ExactSizeIterator for ObjectIter<'a> {}

fn truthy_view(v: View<'_>) -> bool {
    match v {
        View::Undefined | View::Null | View::Func(_) => false,
        View::Bool(b) => b,
        View::Num(n) => n != 0.0 && !n.is_nan(),
        View::Str(s) => !s.is_empty(),
        // recursion follows the nesting of the data: stop and record the trip
        View::Arr(_) if crate::runtime::budget::stop() => false,
        View::Arr(a) => match a.len() {
            0 => false,
            1 => a.get(0).map(|e| truthy_view(e.view())).unwrap_or(false),
            _ => a.iter().any(|e| truthy_view(e.view())),
        },
        View::Obj(o) => o.len() > 0,
    }
}

/// Shared (identical) containers are equal unless they contain NaN (`NaN !== NaN`); the scan
/// visits each distinct container once, so it is linear in the arena, not in the tree.
fn shared_equal(v: View<'_>) -> bool {
    // Keyed by (address, length): since the in-place tail extension, distinct arrays
    // can share an item pointer with different lengths (`$a` and `$append($a, x)`), so the address
    // alone would skip the longer one. Objects use `usize::MAX` as the length.
    fn has_nan(v: View<'_>, seen: &mut std::collections::HashSet<(usize, usize)>) -> bool {
        match v {
            View::Num(n) => n.is_nan(),
            View::Arr(a) => {
                let key = match a {
                    ArrSrc::N(s) => (s.as_ptr() as usize, s.len()),
                    #[cfg(feature = "serde_json")]
                    ArrSrc::F(s) => (s.as_ptr() as usize, s.len()),
                };
                if !seen.insert(key) || crate::runtime::budget::stop() {
                    return false;
                }
                a.iter().any(|e| has_nan(e.view(), seen))
            }
            View::Obj(o) => {
                let key = match o {
                    ObjSrc::N(d) => (d as *const ObjectData<'_> as usize, usize::MAX),
                    #[cfg(feature = "serde_json")]
                    ObjSrc::F(m) => (m as *const serde_json::Map<String, serde_json::Value> as usize, usize::MAX),
                };
                if !seen.insert(key) || crate::runtime::budget::stop() {
                    return false;
                }
                o.iter().any(|(_, e)| has_nan(e.view(), seen))
            }
            _ => false,
        }
    }
    !has_nan(v, &mut std::collections::HashSet::new())
}

fn view_eq(a: View<'_>, b: View<'_>) -> bool {
    match (a, b) {
        // the same container on both sides (`$x = $x`, values that share sub-values): no walk
        // over the tree, which can be exponentially larger than the arena
        (View::Arr(ArrSrc::N(x)), View::Arr(ArrSrc::N(y))) if x.as_ptr() == y.as_ptr() && x.len() == y.len() => {
            shared_equal(a)
        }
        (View::Obj(ObjSrc::N(x)), View::Obj(ObjSrc::N(y))) if std::ptr::eq(x, y) => shared_equal(a),
        (View::Undefined, View::Undefined) | (View::Null, View::Null) => true,
        (View::Bool(x), View::Bool(y)) => x == y,
        (View::Num(x), View::Num(y)) => x == y,
        (View::Str(x), View::Str(y)) => x == y,
        (View::Func(x), View::Func(y)) => match (x, y) {
            (Value::Function(p), Value::Function(q)) => std::ptr::eq(p, q),
            (Value::Regex(p), Value::Regex(q)) => std::ptr::eq(p, q),
            _ => false,
        },
        (View::Arr(_), View::Arr(_)) | (View::Obj(_), View::Obj(_)) if crate::runtime::budget::stop() => false,
        (View::Arr(x), View::Arr(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(p, q)| view_eq(p.view(), q.view()))
        }
        (View::Obj(x), View::Obj(y)) => {
            x.len() == y.len()
                && x.iter().all(|(k, p)| match y.get(k) {
                    Some(q) => view_eq(p.view(), q.view()),
                    None => false,
                })
        }
        _ => false,
    }
}

impl std::fmt::Debug for Value<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Undefined => f.write_str("undefined"),
            _ => match self.to_json_string() {
                Ok(s) => f.write_str(&s),
                Err(_) => f.write_str("<unserialisable>"),
            },
        }
    }
}

/// Run `$body` for every item of `$arr`: native arrays walk their slice directly, foreign (serde_json)
/// arrays go through [`ArrayIter`]. The body is expanded twice so each loop is monomorphic; it must
/// only use `$item` and may `?`, `return` or `continue`.
macro_rules! for_each_item {
    ($arr:expr, $arena:expr, $item:ident => $body:block) => {{
        let __arr: $crate::runtime::value::Value<'_> = $arr;
        if let $crate::runtime::value::Value::Array(__a) = __arr {
            for &$item in __a.items.iter() $body
        } else {
            for $item in __arr.array_iter($arena) $body
        }
    }};
}
pub(crate) use for_each_item;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_is_16_bytes_and_copy() {
        assert_eq!(std::mem::size_of::<Value<'static>>(), 16);
        assert_eq!(std::mem::align_of::<Value<'static>>(), 8);
        fn is_copy<T: Copy>() {}
        is_copy::<Value<'static>>();
        fn sync_send<T: Send + Sync>() {}
        sync_send::<Value<'static>>();
        // Option<Value> uses a niche.
        assert_eq!(std::mem::size_of::<Option<Value<'static>>>(), 16);
        // so does the closure return type (the boxed error fits the tag's unused values)
        assert_eq!(std::mem::size_of::<Result<Value<'static>>>(), 16);
    }

    #[test]
    fn tags_are_explicit() {
        fn tag_of(v: Value<'_>) -> u8 {
            // SAFETY: `Value` is `repr(u8)`, so its first byte is the tag.
            unsafe { *(&v as *const Value<'_> as *const u8) }
        }
        assert_eq!(tag_of(Value::Undefined), tag::UNDEFINED);
        assert_eq!(tag_of(Value::Null), tag::NULL);
        assert_eq!(tag_of(Value::Bool(true)), tag::BOOL);
        assert_eq!(tag_of(Value::Number(1.0)), tag::NUMBER);
        #[cfg(feature = "serde_json")]
        {
            let (m, v) = (serde_json::Map::new(), Vec::new());
            assert_eq!(tag_of(Value::ForeignObject(&m)), tag::FOREIGN_OBJECT);
            assert_eq!(tag_of(Value::ForeignArray(&v)), tag::FOREIGN_ARRAY);
        }
    }

    #[test]
    fn dict_find_is_bounded_and_seeded() {
        // an index without an empty bucket (impossible through the arena) must not loop
        let keys = ["a", "b"];
        let full = DictKeys { keys: &keys, index: &[0, 1], seed: 7 };
        assert_eq!(full.find("zz"), None);
        let bad = DictKeys { keys: &keys, index: &[9, 9], seed: 7 };
        assert_eq!(bad.find("a"), None);
    }

    #[test]
    fn value_is_covariant() {
        fn shrink<'long: 'short, 'short>(v: Value<'long>) -> Value<'short> {
            v
        }
        let _ = shrink(Value::Null);
    }
}
