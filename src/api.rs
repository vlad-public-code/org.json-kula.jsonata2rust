//! Public entry points: [`Engine`], [`Scratch`], [`Document`], [`Expression`], [`Bindings`].
//!
//! The usual flow is `Engine::compile` once per expression, `Engine::parse_json` once per input
//! and `Expression::evaluate` on the hot path with a reused [`Scratch`]; see the crate docs.

use std::collections::HashMap;
use std::sync::Arc;

use crate::compile::call::{hook, register_native_sig};
use crate::compile::eval::compile_program;
pub use crate::compile::CompileOptions;
use crate::compile::{Code, Pool};
use crate::error::{JsonataError, Result};
pub use crate::runtime::arena::Arena;
use crate::runtime::ctx::KeepAlive;
pub use crate::runtime::ctx::{Ctx, Limits};
pub use crate::runtime::document::Document;
use crate::runtime::lambda::Frame;
use crate::runtime::lambda::Signature;
pub(crate) use crate::runtime::shape::EngineInner;
pub use crate::runtime::shape::{EngineStats, Symbol};
pub use crate::runtime::value::Value;
use crate::runtime::value::{flags, FuncData};
pub use crate::runtime::value::{NativeFn, NativeFnPtr};

/// Owns the key interner, the object-shape table and the registry of native functions.
///
/// Cheap to clone (it is an `Arc`) and `Send + Sync`: create one per process (or per tenant) and
/// share it. [`Document`]s and [`Expression`]s keep the inner storage alive, so they may outlive
/// the `Engine` value they were created from. Documents and expressions that are evaluated
/// together must come from the same engine (they share one set of interned keys and shapes).
///
/// # Growth
/// The interned keys and the object shapes are kept for the engine's lifetime: every new key of
/// an ingested object, every field name of a compiled expression and of `$eval` code adds to
/// them. Both tables are capped ([`runtime::shape::MAX_SHAPES`](crate::runtime::shape::MAX_SHAPES),
/// [`MAX_SHAPE_SLOTS`](crate::runtime::shape::MAX_SHAPE_SLOTS),
/// [`MAX_SYMBOLS`](crate::runtime::shape::MAX_SYMBOLS),
/// [`MAX_SYMBOL_BYTES`](crate::runtime::shape::MAX_SYMBOL_BYTES); objects with more than 128 keys
/// or keys longer than 256 bytes never create shapes), so hostile input cannot grow an engine
/// without bound (at most about 100 MiB). Once the shape table is full, objects with new key
/// sets use the slower dictionary representation for the rest of the engine's life. A service
/// that ingests untrusted documents with arbitrary keys should use one engine per trust domain
/// and replace it when [`Engine::stats`] reports `shapes_full` (or periodically).
///
/// Objects built *during evaluation* with keys computed from data (`{$string(id): x}`, `$merge`,
/// group-by results, ...) may add at most
/// [`MAX_RUNTIME_SHAPES`](crate::runtime::shape::MAX_RUNTIME_SHAPES) shapes to the engine (and
/// never set `shapes_full`); past that budget such objects reuse existing shapes or use
/// dictionary mode, with the same results.
///
/// ```
/// use jsonata2rust::{Engine, Scratch};
/// let engine = Engine::new();
/// let expr = engine.compile("$sum(items.(price * qty))").unwrap();
/// let doc = engine.parse_json(r#"{"items":[{"price":2.5,"qty":2},{"price":1,"qty":3}]}"#).unwrap();
/// let mut scratch = Scratch::new();
/// assert_eq!(expr.evaluate(&doc, &mut scratch).unwrap().to_json_string().unwrap(), "8");
/// ```
#[derive(Clone, Default)]
pub struct Engine {
    inner: Arc<EngineInner>,
}

impl Engine {
    /// A new engine with an empty interner and shape table.
    pub fn new() -> Engine {
        Engine { inner: Arc::new(EngineInner::new()) }
    }

    /// Shared storage; clone the `Arc` to keep it alive (what `Document` and `Expression` do).
    pub(crate) fn inner(&self) -> &Arc<EngineInner> {
        &self.inner
    }

    /// Sizes of the engine's shared tables (shapes and interned keys), see "Growth" above.
    pub fn stats(&self) -> EngineStats {
        self.inner.stats()
    }

    /// Intern an object key and return its [`Symbol`] (done automatically at compile time for
    /// field names in expressions and at ingest for document keys).
    pub fn intern(&self, key: &str) -> Symbol {
        self.inner.intern(key)
    }

    /// Parse JSON (`&str`, `&[u8]`, `String`, `Vec<u8>`, ...) straight into the arena
    /// representation of a [`Document`].
    ///
    /// # Errors
    /// Invalid JSON, invalid UTF-8 or nesting deeper than 256 levels give error code `J0001`.
    pub fn parse_json(&self, input: impl AsRef<[u8]>) -> Result<Document> {
        Document::parse(&self.inner, input.as_ref())
    }

    /// Compile a JSONata expression with default options. May take milliseconds; do it once and
    /// reuse the [`Expression`].
    ///
    /// # Errors
    /// Syntax and static errors (`S0xxx`, `T0410`, ...) with their JSONata error code and the
    /// character position in `expr`.
    pub fn compile(&self, expr: &str) -> Result<Expression> {
        self.compile_with(expr, CompileOptions::default())
    }

    /// Compile an expression with explicit [`CompileOptions`]. Configured limits (`max_depth`,
    /// `timeout_ms`, `max_arena_bytes`) are compiled in as guards at every node, mirroring
    /// jsonata's `evaluate` (no guard code exists without them); with one of them set the AST
    /// optimizer, the fused fast paths and the Cranelift kernels are not used.
    ///
    /// # Errors
    /// As [`compile`](Self::compile), plus `S0219` when the text is longer than
    /// [`CompileOptions::max_source_bytes`].
    pub fn compile_with(&self, expr: &str, opts: CompileOptions) -> Result<Expression> {
        self.compile_impl(expr, opts, true)
    }

    /// Compile through the generic closures only: no specialised paths, no operand fusion. This
    /// is the reference the differential tests compare the specialised code against (it is never
    /// faster). Not part of the stable API.
    #[doc(hidden)]
    pub fn compile_reference(&self, expr: &str) -> Result<Expression> {
        self.compile_impl(expr, CompileOptions::default(), false)
    }

    fn compile_impl(&self, expr: &str, opts: CompileOptions, fast: bool) -> Result<Expression> {
        if opts.max_source_bytes != 0 && expr.len() > opts.max_source_bytes {
            return Err(JsonataError::with_args(
                "S0219",
                0,
                &[("value", crate::error::Arg::Num(opts.max_source_bytes as f64))],
            )
            .boxed());
        }
        let ast = parse_for(expr, opts.limits)?;
        let (program, root, pool) = compile_program(&self.inner, &ast, opts.limits, fast, opts.use_cranelift)?;
        drop(ast);
        // the IR is not kept: `explain` lowers the source again
        let global_names: Box<[Box<str>]> = program.global_names.into_iter().map(String::into_boxed_str).collect();
        let slot_by_name: HashMap<String, usize> =
            global_names.iter().enumerate().map(|(i, n)| (n.to_string(), i)).collect();
        Ok(Expression {
            engine: self.inner.clone(),
            source: expr.into(),
            root,
            global_names,
            pool,
            limits: opts.limits,
            slot_by_name,
            wants_jit: opts.use_cranelift,
            lone_surrogates: crate::lexer::may_have_lone_surrogate(expr),
        })
    }

    /// Register a native function under `$name` for expressions compiled afterwards. `signature`
    /// is a JSONata signature such as `"<s-n:s>"` (empty = no validation).
    ///
    /// **Memory:** the registration is leaked (it must be `'static` because compiled expressions
    /// and function values point at it): about 150 bytes without a signature and about 8.6 KiB
    /// with one (the signature's compiled regex), see `docs/memory-and-threads.md`. Registrations
    /// are therefore expected to be few and long-lived. Registering the *same* function under
    /// the same name with the same signature again is detected and costs nothing, so a
    /// per-request `register_function` call does not grow memory.
    pub fn register_function(&self, name: &str, signature: &str, f: NativeFnPtr) -> Result<()> {
        let arity =
            if signature.is_empty() { None } else { Some(Signature::parse(signature)?.param_count().min(254) as u8) };
        // one write lock for check and insert: two threads registering the same function at once
        // leak only one registration; a poisoned lock is still usable (the map is always valid)
        let mut natives = self.inner.ext.natives.write().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = natives.get(name) {
            let same_sig =
                crate::compile::call::native_sig(existing).map(|s| s.definition.as_str()).unwrap_or("") == signature;
            #[allow(unpredictable_function_pointer_comparisons)]
            if same_sig && existing.call == f {
                return Ok(());
            }
        }
        let name: &'static str = Box::leak(name.to_string().into_boxed_str());
        let nf: &'static NativeFn = Box::leak(Box::new(NativeFn {
            name,
            min_args: arity.unwrap_or(0),
            max_args: arity.unwrap_or(u8::MAX),
            call: f,
        }));
        register_native_sig(nf, Some(signature))?;
        natives.insert(name.to_string(), nf);
        drop(natives);
        // `$eval` entries resolved names against the old set of natives. Release, paired with the
        // acquire load in `fn_eval`: a `$eval` that sees the new generation also sees the new
        // native when it resolves names, so it never caches the old resolution under the new key
        self.inner.ext.natives_gen.fetch_add(1, std::sync::atomic::Ordering::Release);
        Ok(())
    }
}

/// Per-thread reusable evaluation state: the bump arena plus bookkeeping. Not shared between
/// threads (`Send` but not `Sync`), so it can be moved to a worker. Every `evaluate*` call resets
/// it first, so the `Value` returned by the previous call must be dead (the borrow checker
/// enforces it). Keep one per worker thread and reuse it: after warm-up its memory stays
/// constant and evaluation takes (almost) nothing from the system allocator.
///
/// # Retained memory
/// The Scratch keeps the arena capacity its evaluations needed, so a steady workload allocates
/// nothing. It gives back the capacity of an outlier on its own: it remembers what the last 16
/// evaluations used, and when it holds more than 1 MiB and more than four times the largest of
/// them, it starts over with an arena of twice that size. A single huge evaluation is therefore
/// released after at most 16 ordinary ones. Bound it more tightly with
/// [`with_retain_limit`](Scratch::with_retain_limit), release it at once with
/// [`shrink_to`](Scratch::shrink_to), or drop the Scratch.
///
/// Retained capacity never counts against [`Limits::max_arena_bytes`] (only what an evaluation
/// itself allocates does). Before an evaluation with an arena limit, a scratch holding more than
/// `max(max_arena_bytes, 16 MiB, its initial capacity)` starts over with a fresh arena, so one
/// large evaluation does not pin memory on a worker that otherwise serves limited ones.
///
/// # Threads
/// A `Scratch` may be moved to another thread (a worker pool can hand it on), and a result may be
/// read by several threads while its `Scratch` stays borrowed:
///
/// ```
/// use jsonata2rust::{Engine, Scratch};
/// let engine = Engine::new();
/// let expr = engine.compile("{'n': $count(a), 'a': a}").unwrap();
/// let doc = engine.parse_json(r#"{"a": [1, 2, 3]}"#).unwrap();
/// let mut scratch = Scratch::new();
/// let v = expr.evaluate(&doc, &mut scratch).unwrap();
/// std::thread::scope(|s| {
///     s.spawn(|| assert_eq!(v.to_json_string().unwrap(), r#"{"n":3,"a":[1,2,3]}"#));
///     s.spawn(|| assert_eq!(v.to_json_string().unwrap(), r#"{"n":3,"a":[1,2,3]}"#));
/// });
/// std::thread::spawn(move || drop(scratch)).join().unwrap();
/// ```
///
/// It is never shared. A `&Scratch` captured by another thread does not compile (`Scratch` is
/// not `Sync`):
///
/// ```compile_fail,E0277
/// let scratch = jsonata2rust::Scratch::new();
/// std::thread::scope(|s| {
///     s.spawn(|| scratch.allocated_bytes());
/// });
/// ```
///
/// nor does its arena:
///
/// ```compile_fail,E0277
/// let scratch = jsonata2rust::Scratch::new();
/// let arena = scratch.arena();
/// std::thread::scope(|s| {
///     s.spawn(move || arena.allocated_bytes());
/// });
/// ```
///
/// One `Scratch` cannot serve two evaluations at once (`evaluate*` takes it by `&mut`):
///
/// ```compile_fail,E0499
/// use jsonata2rust::{Engine, Scratch};
/// let engine = Engine::new();
/// let expr = engine.compile("a").unwrap();
/// let doc = engine.parse_json(r#"{"a": 1}"#).unwrap();
/// let mut scratch = Scratch::new();
/// std::thread::scope(|s| {
///     s.spawn(|| expr.evaluate(&doc, &mut scratch).map(|v| v.as_f64()));
///     s.spawn(|| expr.evaluate(&doc, &mut scratch).map(|v| v.as_f64()));
/// });
/// ```
///
/// and it cannot move to another thread while a result still borrows it:
///
/// ```compile_fail,E0505
/// use jsonata2rust::{Engine, Scratch};
/// let engine = Engine::new();
/// let expr = engine.compile("a").unwrap();
/// let doc = engine.parse_json(r#"{"a": 1}"#).unwrap();
/// let mut scratch = Scratch::new();
/// let v = expr.evaluate(&doc, &mut scratch).unwrap();
/// let h = std::thread::spawn(move || drop(scratch));
/// println!("{}", v.to_json_string().unwrap());
/// h.join().unwrap();
/// ```
pub struct Scratch {
    arena: Arena,
    keepalive: KeepAlive,
    /// capacity asked for at creation (`with_capacity`)
    initial: usize,
    /// explicit retention cap (`with_retain_limit`)
    retain_limit: Option<usize>,
    /// arena bytes used by the last [`PEAKS`] evaluations (ring buffer), for the automatic
    /// release of outlier capacity
    peaks: [usize; PEAKS],
    peak_at: usize,
}

/// Evaluations a `Scratch` remembers for its automatic retention policy.
const PEAKS: usize = 16;
/// Capacity a `Scratch` always may keep, whatever its recent evaluations used.
const AUTO_RETAIN_FLOOR: usize = 1 << 20;

/// Capacity a `Scratch` may keep between limited evaluations at least (see [`Scratch`]).
const DEFAULT_RETAIN_BYTES: usize = 16 << 20;

impl std::fmt::Debug for Scratch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Scratch").field("allocated_bytes", &self.arena.allocated_bytes()).finish()
    }
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine").field("id", &self.inner.id()).field("stats", &self.inner.stats()).finish()
    }
}

impl Default for Scratch {
    fn default() -> Self {
        Self::new()
    }
}

impl Scratch {
    /// An empty scratch; the arena grows on first use.
    pub fn new() -> Scratch {
        Scratch::with_arena(Arena::new(), 0)
    }
    /// A scratch whose arena starts with `arena_bytes` of capacity (avoids growth in the first
    /// evaluations when the working-set size is known).
    pub fn with_capacity(arena_bytes: usize) -> Scratch {
        Scratch::with_arena(Arena::with_capacity(arena_bytes), arena_bytes)
    }
    fn with_arena(arena: Arena, initial: usize) -> Scratch {
        Scratch { arena, keepalive: Default::default(), initial, retain_limit: None, peaks: [0; PEAKS], peak_at: 0 }
    }
    /// Same scratch, but whenever it is reset (every evaluation starts with a reset) while holding
    /// more than `bytes` of arena capacity, the arena is released and starts over (at the
    /// initial capacity). Use it to bound the memory a long-lived worker keeps after an
    /// occasional large evaluation.
    pub fn with_retain_limit(mut self, bytes: usize) -> Scratch {
        self.retain_limit = Some(bytes);
        self
    }
    /// Set or clear the retention cap of [`with_retain_limit`](Self::with_retain_limit).
    pub fn set_retain_limit(&mut self, bytes: Option<usize>) {
        self.retain_limit = bytes;
    }
    /// Release the arena when it holds more than `cap` bytes (it is empty: called on reset).
    fn trim(&mut self, cap: usize) {
        if self.arena.allocated_bytes() > cap {
            self.arena = if self.initial == 0 { Arena::new() } else { Arena::with_capacity(self.initial) };
        }
    }
    /// Release everything (as [`reset`](Self::reset) does) and, if the arena then holds more than
    /// `max_retained` bytes, replace it by one of at most `max_retained` bytes (no larger than
    /// what the recent evaluations used). Use it to give memory back at once, e.g. when a worker
    /// goes idle.
    pub fn shrink_to(&mut self, max_retained: usize) {
        self.reset();
        if self.arena.allocated_bytes() > max_retained {
            let recent = self.peaks.iter().copied().max().unwrap_or(0);
            let cap = max_retained.min(recent.max(self.initial));
            self.arena = if cap == 0 { Arena::new() } else { Arena::with_capacity(cap) };
        }
    }
    /// The evaluation arena. Results of an evaluation borrow it.
    #[inline]
    pub fn arena(&self) -> &Arena {
        &self.arena
    }
    /// Release all values created so far, keeping capacity. Requires `&mut self`, so no
    /// `Value` from the previous evaluation can still be alive.
    pub fn reset(&mut self) {
        let used = self.arena.used_bytes();
        if used != 0 {
            self.peaks[self.peak_at] = used;
            self.peak_at = (self.peak_at + 1) % PEAKS;
        }
        self.arena.reset();
        self.keepalive.clear();
        if let Some(cap) = self.retain_limit {
            self.trim(cap);
        } else {
            self.auto_trim();
        }
    }
    /// The automatic retention policy (see "Retained memory" above): one compare per reset.
    #[inline]
    fn auto_trim(&mut self) {
        let held = self.arena.allocated_bytes();
        if held <= AUTO_RETAIN_FLOOR.max(self.initial) {
            return;
        }
        let recent = self.peaks.iter().copied().max().unwrap_or(0);
        if held / 4 > recent {
            let cap = recent.saturating_mul(2).next_power_of_two().max(self.initial);
            self.arena = if cap == 0 { Arena::new() } else { Arena::with_capacity(cap) };
        }
    }
    /// Bytes the arena currently holds from the system allocator.
    pub fn allocated_bytes(&self) -> usize {
        self.arena.allocated_bytes()
    }
}

enum Binding {
    #[cfg(feature = "serde_json")]
    Json(serde_json::Value),
    Native(&'static NativeFn),
}

/// Variable bindings for an evaluation (`$name` not defined in the expression).
///
/// `Send + Sync`: one `Bindings` can be shared by reference between threads. JSON values are
/// copied into the bindings when set; native functions are bound by reference.
///
/// ```
/// use jsonata2rust::{Engine, Scratch};
/// let engine = Engine::new();
/// let expr = engine.compile("price * $rate").unwrap();
/// let doc = engine.parse_json(r#"{"price": 10}"#).unwrap();
/// let mut b = expr.bindings();
/// b.set("rate", &serde_json::json!(1.25)).unwrap();
/// let mut scratch = Scratch::new();
/// assert_eq!(expr.evaluate_with(&doc, &b, &mut scratch).unwrap().as_f64(), Some(12.5));
/// ```
#[derive(Default)]
pub struct Bindings {
    entries: Vec<(String, Binding)>,
    /// name -> index in `entries`
    index: HashMap<String, usize>,
}

impl std::fmt::Debug for Bindings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.entries.iter().map(|(n, _)| n)).finish()
    }
}

impl Bindings {
    /// An empty set of bindings.
    pub fn new() -> Bindings {
        Bindings::default()
    }

    fn put(&mut self, name: &str, b: Binding) {
        // `$rate` and `rate` name the same variable
        let name = name.strip_prefix('$').unwrap_or(name);
        match self.index.get(name) {
            Some(&i) => self.entries[i].1 = b,
            None => {
                self.index.insert(name.to_string(), self.entries.len());
                self.entries.push((name.to_string(), b));
            }
        }
    }

    /// Bind `$name` to a JSON value (`name` with or without the leading `$`). The value is cloned
    /// into the bindings once; evaluation then reads it in place without further copying.
    /// Setting a name again replaces it.
    #[cfg(feature = "serde_json")]
    pub fn set(&mut self, name: &str, value: &serde_json::Value) -> Result<()> {
        self.put(name, Binding::Json(value.clone()));
        Ok(())
    }

    /// Bind `$name` to a native function (it may shadow a built-in).
    pub fn set_function(&mut self, name: &str, f: &'static NativeFn) {
        self.put(name, Binding::Native(f));
    }

    /// Number of bound names.
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    /// True when nothing is bound.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// A compiled JSONata expression. Immutable, `Send + Sync`; share by reference or `Arc` and
/// evaluate from any number of threads at once, each with its own [`Scratch`].
///
/// # Result lifetimes
/// [`evaluate`](Self::evaluate), `evaluate_serde` and the `evaluate_*with*` methods return a
/// [`Value`] that borrows **the expression, the input (document or `serde_json::Value`) and the
/// `Scratch`**. The expression owns the constants (string literals, compiled regexes) and the
/// compiled code that function values point to, and a result can point straight into them: no
/// constant is copied per evaluation (which keeps steady-state evaluation allocation-free), and
/// the borrow checker, not a run-time check or reference count, keeps such a result from
/// outliving the expression (so the result needs no `unsafe` either). Serialise the result
/// (`to_json_string`, `write_json`) or convert it (`to_serde`) before the next evaluation on the
/// same `Scratch`, and before the expression or the input is dropped; the borrow checker
/// enforces this.
///
/// Repeated and concurrent evaluation is not affected: the borrow of the expression is shared
/// (`&self`), so any number of results of one expression, on one thread or many, may be alive at
/// once; only the `Scratch` is borrowed exclusively. What does need care is a temporary
/// expression: `engine.compile(..)?.evaluate(&doc, &mut scratch)?` in one statement drops the
/// expression at the end of the statement, so its result cannot be kept (`E0716`); bind the
/// expression with `let` first (see [`evaluate`](Self::evaluate)).
///
/// `evaluate_owned` and `evaluate_serde_owned` (feature `serde_json`: an owned
/// `serde_json::Value`, `None` for `undefined`), [`evaluate_json`](Self::evaluate_json),
/// [`evaluate_to_writer`](Self::evaluate_to_writer) and [`Value::to_json_string`] give results
/// that borrow nothing.
///
/// # Errors
/// Run-time errors carry the JSONata error code (`T2001`, `D3030`, `D1011`, ...), see
/// [`JsonataError`].
pub struct Expression {
    engine: Arc<EngineInner>,
    /// source text (for `Debug` and `explain`)
    source: Box<str>,
    root: Code,
    /// names of the global frame's slots (`$$`, referenced external names)
    global_names: Box<[Box<str>]>,
    #[allow(dead_code)]
    pub(crate) pool: Arc<Pool>,
    limits: Limits,
    slot_by_name: HashMap<String, usize>,
    /// the Cranelift option was set (`CompileOptions::with_cranelift(true)`)
    wants_jit: bool,
    /// the source may contain lone-surrogate escapes (see `Ctx::lone_surrogates`)
    lone_surrogates: bool,
}

impl std::fmt::Debug for Expression {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Expression").field("source", &self.source).field("limits", &self.limits).finish()
    }
}

impl Expression {
    /// A fresh, empty set of bindings for this expression.
    pub fn bindings(&self) -> Bindings {
        Bindings::new()
    }

    /// Text dump of the lowered plan (frame layout, tuple-mode paths, resolved built-ins).
    pub fn explain(&self) -> String {
        let mut notes = Vec::new();
        if self.limits.any() {
            notes.push(format!("limits: {:?}", self.limits));
        }
        if self.wants_jit {
            #[cfg(feature = "cranelift")]
            match &self.pool.jit {
                Some(j) => {
                    let sites = j.sites();
                    let list = if sites.is_empty() { "no eligible sites".to_string() } else { sites.join(", ") };
                    match j.disabled_reason() {
                        Some(why) => notes.push(format!("cranelift: {list} (then disabled: {why})")),
                        None => notes.push(format!("cranelift: {list}")),
                    }
                }
                None if self.limits.any() => notes.push("cranelift: not used (limits configured)".to_string()),
                None => notes.push("cranelift: not used (unsupported host or layout probe failed)".to_string()),
            }
            #[cfg(not(feature = "cranelift"))]
            notes.push("cranelift: not compiled in (enable the `cranelift` cargo feature)".to_string());
        }
        // the IR is not kept in the expression: lower the source again, which
        // gives the same plan unless natives were registered on the engine since
        match parse_for(&self.source, self.limits).and_then(|ast| crate::compile::eval::lower_only(&self.engine, &ast))
        {
            Ok(program) => crate::ir::explain::explain(&program, &notes),
            Err(e) => format!("(cannot lower the expression again: {e})\n"),
        }
    }

    fn run<'a, F>(&'a self, mk_input: F, b: &'a Bindings, scratch: &'a mut Scratch) -> Result<Value<'a>>
    where
        F: FnOnce(&'a Arena) -> Value<'a>,
    {
        scratch.reset();
        if self.limits.max_arena_bytes != 0 && scratch.retain_limit.is_none() {
            // A limited evaluation does not inherit a huge arena
            let cap = self.limits.max_arena_bytes.max(DEFAULT_RETAIN_BYTES).max(scratch.initial);
            scratch.trim(cap);
        }
        let scratch: &'a Scratch = scratch;
        let arena = &scratch.arena;
        let input = mk_input(arena);
        let mut ctx = Ctx::with_hook(arena, &self.engine, 0, hook);
        ctx.engine_arc = Some(&self.engine);
        ctx.keepalive = Some(&scratch.keepalive);
        ctx.cmp_hook = crate::compile::call::cmp_hook;
        ctx.limits = self.limits;
        ctx.lone_surrogates = self.lone_surrogates;
        // the evaluating thread's stack (cached per thread; a fallback budget where the platform
        // cannot report it), so the run-time checks also work on threads other than the compiler's
        ctx.stack_low = crate::runtime::stack::low();
        if self.limits.any() {
            ctx.started = Some(std::time::Instant::now());
        }
        // global frame: `$$`, referenced external names, extra binding names (for `$eval`)
        // sized once (perf-log 7th entry: growing an empty bump vector cost a reallocation per evaluation)
        let first_extra = self.global_names.len();
        let global = if b.entries.is_empty() {
            // no extra names: the frame borrows the expression's list (no copy per evaluation)
            Frame::with_owned_names(arena, None, &self.global_names)
        } else {
            let mut names: bumpalo::collections::Vec<'a, &'a str> =
                bumpalo::collections::Vec::with_capacity_in(first_extra + b.entries.len(), arena.bump());
            names.extend(self.global_names.iter().map(|n| &**n));
            for (n, _) in &b.entries {
                if !self.slot_by_name.contains_key(n) {
                    names.push(n.as_str());
                }
            }
            Frame::with_names(arena, None, names.into_bump_slice())
        };
        global.set(0, input);
        // extra names were appended above in the order of `b.entries`
        let mut extra = first_extra;
        for (n, bv) in b.entries.iter() {
            let slot = match self.slot_by_name.get(n) {
                Some(s) => *s,
                None => {
                    extra += 1;
                    extra - 1
                }
            };
            if slot == 0 {
                continue;
            }
            let v = match bv {
                #[cfg(feature = "serde_json")]
                Binding::Json(j) => Value::from_serde(arena, j),
                Binding::Native(f) => Value::Function(arena.bump().alloc(FuncData::Native(f))),
            };
            global.set(slot, v);
        }
        let input = if input.is_array() && !input.is_sequence() {
            arena.array(&[input], flags::SEQUENCE | flags::OUTER)
        } else {
            input
        };
        // Records of infallible walkers that stopped early (stack exhausted, out of time) belong to
        // this evaluation only: an enclosing evaluation (a native that evaluates another
        // expression) gets its own back afterwards.
        let outer_trip = crate::runtime::stack::take();
        let budget = match (self.limits.timeout_ms, ctx.started) {
            (ms, Some(t0)) if ms != 0 => Some(crate::runtime::budget::enter(t0 + std::time::Duration::from_millis(ms))),
            _ => None,
        };
        // The arena refuses to grow past the evaluation's budget (or the hard cap), so a single
        // step cannot exhaust memory; the allocation failure is a panic in the arena, caught
        // here and reported as D1014. Retained capacity is usable on top. This
        // needs `panic = "unwind"`; under `panic = "abort"` the failure aborts.
        let bump = arena.bump();
        bump.set_allocation_limit(Some(arena.allocated_bytes().saturating_add(self.limits.arena_cap())));
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (self.root)(&mut ctx, input, global)));
        bump.set_allocation_limit(None);
        let tripped = crate::runtime::stack::take();
        crate::runtime::stack::restore(outer_trip);
        let out_of_time = budget.map(crate::runtime::budget::leave).unwrap_or(false);
        let r = match r {
            Ok(r) => r,
            Err(p) if is_allocation_failure(&*p) => Err(ctx.arena_err()),
            Err(p) => std::panic::resume_unwind(p),
        };
        if out_of_time {
            // a walker (comparison, `**`, serialisation, ...) stopped at the deadline: void result
            return Err(crate::compile::guard_err(&self.limits, false));
        }
        if tripped {
            // an infallible walker (deep comparison, flatten, ...) stopped early: its result is void
            return Err(JsonataError::with_args("D1011", 0, &[("value", 0.0.into())]).boxed());
        }
        r
    }

    /// A document's keys and shapes belong to the engine that parsed it; reading it with an
    /// expression compiled by another engine would resolve fields to the wrong slots.
    fn check_doc(&self, doc: &Document) -> Result<()> {
        if doc.engine().id() == self.engine.id() {
            Ok(())
        } else {
            Err(Box::new(JsonataError::custom(
                "D1040",
                0,
                "The document was parsed by a different Engine than the one that compiled this expression",
            )))
        }
    }

    /// Evaluate against an ingested document. The result borrows the expression, the document
    /// and the scratch (see [Result lifetimes](Expression#result-lifetimes)); for a result that
    /// borrows nothing use `evaluate_owned`. An expression whose result is JSONata `undefined`
    /// yields `Value::Undefined`.
    ///
    /// Bind the expression with `let`, then evaluate it as often as needed:
    ///
    /// ```
    /// use jsonata2rust::{Engine, Scratch};
    /// let engine = Engine::new();
    /// let doc = engine.parse_json(r#"{"a": 1}"#)?;
    /// let mut scratch = Scratch::new();
    /// let expr = engine.compile("a + 1")?;
    /// let v = expr.evaluate(&doc, &mut scratch)?;
    /// assert_eq!(v.as_f64(), Some(2.0));
    /// # Ok::<(), Box<jsonata2rust::JsonataError>>(())
    /// ```
    ///
    /// A result cannot outlive a temporary expression: compiling and evaluating in one statement
    /// and keeping the result does not compile (`E0716`, the expression is dropped at the end of
    /// the statement):
    ///
    /// ```compile_fail,E0716
    /// use jsonata2rust::{Engine, Scratch};
    /// let engine = Engine::new();
    /// let doc = engine.parse_json(r#"{"a": 1}"#)?;
    /// let mut scratch = Scratch::new();
    /// let v = engine.compile("a + 1")?.evaluate(&doc, &mut scratch)?;
    /// assert_eq!(v.as_f64(), Some(2.0));
    /// # Ok::<(), Box<jsonata2rust::JsonataError>>(())
    /// ```
    pub fn evaluate<'a>(&'a self, doc: &'a Document, scratch: &'a mut Scratch) -> Result<Value<'a>> {
        static EMPTY: std::sync::OnceLock<Bindings> = std::sync::OnceLock::new();
        self.check_doc(doc)?;
        self.run(|_| doc.root(), EMPTY.get_or_init(Bindings::new), scratch)
    }

    /// Evaluate against a `serde_json::Value` in place (no ingest). The cost is proportional to
    /// the part of the input the expression touches. Key order of objects follows the caller's
    /// `serde_json::Map` (sorted unless `serde_json/preserve_order` is enabled).
    ///
    /// The result borrows the expression, `json` and the scratch (see
    /// [Result lifetimes](Expression#result-lifetimes)); for a result that borrows nothing use
    /// [`evaluate_serde_owned`](Self::evaluate_serde_owned).
    #[cfg(feature = "serde_json")]
    pub fn evaluate_serde<'a>(&'a self, json: &'a serde_json::Value, scratch: &'a mut Scratch) -> Result<Value<'a>> {
        static EMPTY: std::sync::OnceLock<Bindings> = std::sync::OnceLock::new();
        self.run(|a| Value::from_serde(a, json), EMPTY.get_or_init(Bindings::new), scratch)
    }

    /// [`evaluate`](Self::evaluate) with the result converted to an owned `serde_json::Value`
    /// that borrows nothing: it may outlive the expression and the document, and the scratch is
    /// free for the next evaluation as soon as the call returns. `None` is JSONata `undefined`.
    ///
    /// The conversion is [`Value::to_serde`]: integral numbers become JSON integers, function
    /// and regex values become `""`, and key order follows `serde_json::Map` (sorted unless
    /// `serde_json/preserve_order` is enabled). A result can share sub-values, so its tree can
    /// be far larger than the arena it was built in; the conversion stops with `D1015` past
    /// [`MAX_SERDE_NODES`](crate::runtime::json::MAX_SERDE_NODES) nodes, or past
    /// [`Limits::max_arena_bytes`] nodes when the expression has that limit (every value in a
    /// JSON text takes at least one byte, so this is about as strict as the text cap that
    /// [`evaluate_json`](Self::evaluate_json) applies under the same limit). Costs one
    /// allocation per string, array and object of the result; use [`evaluate`](Self::evaluate)
    /// and serialise directly on a hot path.
    ///
    /// A function that compiles an expression itself can return the result:
    ///
    /// ```
    /// use jsonata2rust::{error::Result, Document, Engine, Scratch};
    ///
    /// fn total(engine: &Engine, doc: &Document, scratch: &mut Scratch) -> Result<Option<serde_json::Value>> {
    ///     engine.compile("$sum(items.price)")?.evaluate_owned(doc, scratch)
    /// }
    ///
    /// let engine = Engine::new();
    /// let doc = engine.parse_json(r#"{"items":[{"price":2},{"price":3}]}"#)?;
    /// let mut scratch = Scratch::new();
    /// assert_eq!(total(&engine, &doc, &mut scratch)?, Some(serde_json::json!(5)));
    /// let undefined = engine.compile("nothing")?.evaluate_owned(&doc, &mut scratch)?;
    /// assert_eq!(undefined, None);
    /// # Ok::<(), Box<jsonata2rust::JsonataError>>(())
    /// ```
    #[cfg(feature = "serde_json")]
    pub fn evaluate_owned(&self, doc: &Document, scratch: &mut Scratch) -> Result<Option<serde_json::Value>> {
        let v = self.evaluate(doc, scratch)?;
        self.owned_result(v)
    }

    /// [`evaluate_serde`](Self::evaluate_serde) with the result converted to an owned
    /// `serde_json::Value` that borrows nothing; `None` is JSONata `undefined`. Conversion and
    /// size cap as in [`evaluate_owned`](Self::evaluate_owned).
    ///
    /// ```
    /// use jsonata2rust::{Engine, Scratch};
    /// let engine = Engine::new();
    /// let expr = engine.compile("{'n': $count(a), 'first': a[0]}")?;
    /// let out = expr.evaluate_serde_owned(&serde_json::json!({"a": ["x", "y"]}), &mut Scratch::new())?;
    /// assert_eq!(out, Some(serde_json::json!({"n": 2, "first": "x"})));
    /// # Ok::<(), Box<jsonata2rust::JsonataError>>(())
    /// ```
    #[cfg(feature = "serde_json")]
    pub fn evaluate_serde_owned(
        &self,
        json: &serde_json::Value,
        scratch: &mut Scratch,
    ) -> Result<Option<serde_json::Value>> {
        let v = self.evaluate_serde(json, scratch)?;
        self.owned_result(v)
    }

    /// The owned form of a result (`None` = undefined), capped as documented on
    /// [`evaluate_owned`](Self::evaluate_owned).
    #[cfg(feature = "serde_json")]
    fn owned_result(&self, v: Value<'_>) -> Result<Option<serde_json::Value>> {
        if v.is_undefined() {
            return Ok(None);
        }
        let max_nodes = match self.limits.max_arena_bytes {
            0 => crate::runtime::json::MAX_SERDE_NODES,
            n => n.min(crate::runtime::json::MAX_SERDE_NODES),
        };
        v.to_serde_limited(max_nodes).map(Some)
    }

    /// Evaluate against a document with variable [`Bindings`]. The result borrows the
    /// expression, the document, the bindings and the scratch (see
    /// [Result lifetimes](Expression#result-lifetimes)).
    pub fn evaluate_with<'a>(
        &'a self,
        doc: &'a Document,
        b: &'a Bindings,
        scratch: &'a mut Scratch,
    ) -> Result<Value<'a>> {
        self.check_doc(doc)?;
        self.run(|_| doc.root(), b, scratch)
    }

    /// Like [`evaluate_with`](Self::evaluate_with) with an optional input (`None` = undefined) and
    /// an optional result (`None` = undefined). The result borrows the expression, the document,
    /// the bindings and the scratch (see [Result lifetimes](Expression#result-lifetimes)).
    pub fn evaluate_with_opt<'a>(
        &'a self,
        doc: Option<&'a Document>,
        b: &'a Bindings,
        scratch: &'a mut Scratch,
    ) -> Result<Option<Value<'a>>> {
        if let Some(d) = doc {
            self.check_doc(d)?;
        }
        let v = self.run(
            |_| match doc {
                Some(d) => d.root(),
                None => Value::Undefined,
            },
            b,
            scratch,
        )?;
        Ok(if v.is_undefined() { None } else { Some(v) })
    }

    /// [`evaluate_serde`](Self::evaluate_serde) with bindings, an optional input (`None` =
    /// undefined) and an optional result (`None` = undefined). The result borrows the expression,
    /// `json`, the bindings and the scratch (see [Result lifetimes](Expression#result-lifetimes)).
    #[cfg(feature = "serde_json")]
    pub fn evaluate_serde_with_opt<'a>(
        &'a self,
        json: Option<&'a serde_json::Value>,
        b: &'a Bindings,
        scratch: &'a mut Scratch,
    ) -> Result<Option<Value<'a>>> {
        let v = self.run(
            |a| match json {
                Some(j) => Value::from_serde(a, j),
                None => Value::Undefined,
            },
            b,
            scratch,
        )?;
        Ok(if v.is_undefined() { None } else { Some(v) })
    }

    /// Evaluate against a document and write the result as JSON text to `w` (nothing for
    /// `undefined`), without building a `String` or a `serde_json::Value` first. The text is
    /// capped (`D1015`): at `opts.max_bytes` when set, else at [`Limits::max_arena_bytes`] when
    /// the expression has that limit (a result that shares sub-values can serialise to far more
    /// than it occupies), else not at all. Returns whether anything was written. Nothing stays
    /// borrowed after the call.
    ///
    /// ```
    /// use jsonata2rust::{Engine, JsonOptions, Scratch};
    /// let engine = Engine::new();
    /// let expr = engine.compile("items.price").unwrap();
    /// let doc = engine.parse_json(r#"{"items":[{"price":1},{"price":2}]}"#).unwrap();
    /// let mut out = Vec::new();
    /// expr.evaluate_to_writer(&doc, &mut Scratch::new(), &mut out, JsonOptions::default()).unwrap();
    /// assert_eq!(out, b"[1,2]");
    /// ```
    pub fn evaluate_to_writer(
        &self,
        doc: &Document,
        scratch: &mut Scratch,
        w: &mut dyn std::io::Write,
        opts: crate::runtime::json::JsonOptions,
    ) -> Result<bool> {
        let opts = if opts.max_bytes == 0 { opts.with_max_bytes(self.limits.max_arena_bytes) } else { opts };
        let v = self.evaluate(doc, scratch)?;
        if v.is_undefined() {
            return Ok(false);
        }
        v.write_json_opts(w, opts)?;
        Ok(true)
    }

    /// Convenience one-shot: ingest `json`, evaluate with a throw-away scratch and return the
    /// JSON text of the result (empty string = undefined). Allocates; use the other methods on a
    /// hot path. With [`Limits::max_arena_bytes`] set, the text is capped at that size as well
    /// (`D1015`): a result that shares sub-values can serialise to far more than it occupies.
    /// The returned `String` borrows nothing; for an owned tree see `evaluate_owned`.
    pub fn evaluate_json(&self, json: &str) -> Result<String> {
        let engine = Engine { inner: self.engine.clone() };
        let doc = engine.parse_json(json)?;
        let mut scratch = Scratch::new();
        let v = self.evaluate(&doc, &mut scratch)?;
        v.to_json_string_opts(crate::runtime::json::JsonOptions::default().with_max_bytes(self.limits.max_arena_bytes))
    }
}

/// Parse `expr` and optimise it unless limits are set (the optimizer changes node counts, which
/// the depth limit counts).
fn parse_for(expr: &str, limits: Limits) -> Result<crate::ast::Ast> {
    let ast = crate::parser::parse(expr)?;
    let prev = crate::runtime::stack::take();
    let ast = if limits.any() { ast } else { crate::optimizer::optimize(ast) };
    if crate::runtime::stack::take() {
        crate::runtime::stack::restore(prev);
        return Err(crate::runtime::stack::too_deep(0));
    }
    crate::runtime::stack::restore(prev);
    Ok(ast)
}

/// A panic raised by the arena (bumpalo) when an allocation is refused: the allocation limit set
/// for the evaluation was reached, the system allocator failed, or a size overflowed.
fn is_allocation_failure(p: &(dyn std::any::Any + Send)) -> bool {
    let msg = p.downcast_ref::<&str>().copied().or_else(|| p.downcast_ref::<String>().map(|s| s.as_str()));
    matches!(msg, Some(m) if m.starts_with("encountered allocation error")
        || m == "out of memory"
        || m == "capacity overflow"
        || m == "requested allocation size overflowed")
}

#[allow(dead_code)]
fn _assert(_: &JsonataError) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_traits() {
        fn ss<T: Send + Sync>() {}
        fn s<T: Send>() {}
        ss::<Engine>();
        ss::<EngineInner>();
        ss::<Document>();
        ss::<Expression>();
        ss::<Bindings>();
        s::<Arena>();
        s::<Scratch>();
    }
}
