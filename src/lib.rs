//! # jsonata2rust
//!
//! [JSONata](https://jsonata.org) compiled to native Rust closures. A JSONata expression is
//! parsed, analysed and turned once into a tree of closures ([`Expression`]); evaluating it
//! against many JSON inputs is then fast, and with a reused [`Scratch`] it takes few or no
//! system allocations in steady state (none for field access, paths and filters; a handful for
//! most built-in calls; see `tests/memory.rs`). The evaluator passes the full official JSONata
//! test suite (jsonata 2.2.2, 1,686 cases) for both input kinds.
//!
//! This crate was written by Claude (Anthropic's AI model) under the direction of the project
//! owner. The parser, the error-message catalogue, signature validation and the date/number
//! picture-string code are Rust translations of the reference jsonata-js 2.x sources (MIT,
//! © IBM Corp.); see the README and `LICENSE`.
//!
//! ## Quick start
//!
//! ```
//! use jsonata2rust::{Engine, Scratch};
//!
//! let engine = Engine::new();                                  // once per process
//! let expr = engine.compile("$sum(orders.(price * qty))").unwrap(); // once per expression
//! let mut scratch = Scratch::new();                            // once per thread, reused
//!
//! // Input kind 1: bytes / text, ingested into a `Document`.
//! let doc = engine.parse_json(r#"{"orders":[{"price":2.5,"qty":4},{"price":1,"qty":3}]}"#).unwrap();
//! let out = expr.evaluate(&doc, &mut scratch).unwrap();
//! assert_eq!(out.to_json_string().unwrap(), "13");
//!
//! // Input kind 2: a `serde_json::Value` you already hold, evaluated in place (no ingest).
//! let json = serde_json::json!({"orders": [{"price": 2.5, "qty": 4}]});
//! let out = expr.evaluate_serde(&json, &mut scratch).unwrap();
//! assert_eq!(out.as_f64(), Some(10.0));
//! ```
//!
//! The returned [`Value`] borrows the expression, the input *and* the scratch: the expression
//! owns the constants and compiled code a result can point into, which keeps steady-state
//! evaluation free of copies and of `unsafe` at the result boundary. Serialise it
//! (`to_json_string`, `write_json`) or convert it (`to_serde`) before the next evaluation on that
//! scratch. Repeated and concurrent evaluation of one expression is unaffected (the expression is
//! borrowed shared, only the scratch exclusively), but the expression needs a `let`:
//! `engine.compile(..)?.evaluate(..)` in one statement drops the expression while its result is
//! still in use. `Expression::evaluate_owned` and `Expression::evaluate_serde_owned` (feature
//! `serde_json`) return an owned `serde_json::Value` that borrows nothing (`None` for
//! `undefined`), so even that form works and a function that compiles an expression itself can
//! return the result:
//!
//! ```
//! # use jsonata2rust::{Engine, Scratch};
//! # let engine = Engine::new();
//! # let mut scratch = Scratch::new();
//! let doc = engine.parse_json(r#"{"a": [1, 2, 3]}"#).unwrap();
//! let owned = engine.compile("a[1]").unwrap().evaluate_owned(&doc, &mut scratch).unwrap();
//! assert_eq!(owned, Some(serde_json::json!(2)));
//! ```
//!
//! [`Expression::evaluate_json`] and [`Expression::evaluate_to_writer`] give JSON text instead.
//!
//! ## Bindings
//!
//! Variables that the expression does not define itself are supplied per evaluation:
//!
//! ```
//! # use jsonata2rust::{Engine, Scratch};
//! # let engine = Engine::new();
//! let expr = engine.compile("$sum(items.price) * (1 + $vat)").unwrap();
//! let doc = engine.parse_json(r#"{"items":[{"price":10},{"price":30}]}"#).unwrap();
//! let mut b = expr.bindings();
//! b.set("vat", &serde_json::json!(0.25)).unwrap();
//! let mut scratch = Scratch::new();
//! let out = expr.evaluate_with(&doc, &b, &mut scratch).unwrap();
//! assert_eq!(out.as_f64(), Some(50.0));
//! ```
//!
//! ## Native functions
//!
//! Register a Rust function with [`Engine::register_function`] *before* compiling expressions
//! that call it; it then resolves statically like a built-in, with optional JSONata signature
//! validation (`"<n:n>"`). Registrations are leaked by design (see its documentation).
//!
//! ```
//! use jsonata2rust::{api::Ctx, error::Result, Engine, Scratch, Value};
//!
//! fn triple<'a>(_ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
//!     Ok(args.first().and_then(|v| v.as_f64()).map_or(Value::Undefined, |n| Value::Number(n * 3.0)))
//! }
//!
//! let engine = Engine::new();
//! engine.register_function("triple", "<n:n>", triple).unwrap();
//! let expr = engine.compile("$triple(a) + 1").unwrap();
//! let doc = engine.parse_json(r#"{"a": 5}"#).unwrap();
//! assert_eq!(expr.evaluate(&doc, &mut Scratch::new()).unwrap().as_f64(), Some(16.0));
//! ```
//!
//! ## Errors
//!
//! Every fallible call returns [`error::Result`], whose error is a boxed [`error::JsonataError`]
//! carrying the JSONata error code of the reference implementation (`S0201` syntax, `T2001`
//! type, `D3030` cast, `D1011` depth limit, `J0001` invalid JSON input, ...) and its message
//! text (both checked by the official suite), plus a position (a character offset into the
//! expression; it may differ from jsonata-js in some cases, and is 0 when unknown).
//!
//! ```
//! # use jsonata2rust::Engine;
//! let engine = Engine::new();
//! let err = engine.compile("1 +").map(|_| ()).unwrap_err();
//! assert_eq!(err.code, "S0207");
//! ```
//!
//! ## Limits
//!
//! [`Limits`] (passed in [`CompileOptions`] to [`Engine::compile_with`]) bound recursion depth
//! (`max_depth`, `D1011`), wall-clock time (`timeout_ms`, `D1012`), the length of ranges and
//! `$append` results (`max_sequence`, `D2015`) and arena memory (`max_arena_bytes`, `D1014`).
//! Depth, time and arena limits are checked before and after every plan node and at every
//! lambda call; the arena also refuses to grow past `max_arena_bytes`, and long-running
//! built-ins poll the clock. Setting one of these three turns off the AST optimizer, the fused
//! fast paths and the Cranelift kernels for that expression. For expressions from untrusted
//! sources start from [`CompileOptions::untrusted`] and read `SECURITY.md`. Independently of
//! limits, expressions nested deeper than the parser's limit or than the evaluating thread's
//! stack allows, deep lambda recursion and values nested deeply at run time fail with
//! `S0218`/`D1011` instead of overflowing the native stack. JSON input nesting is limited to 256
//! levels.
//!
//! ## Threads
//!
//! [`Engine`], [`Expression`], [`Document`] and [`Bindings`] are `Send + Sync`; share them by
//! reference or `Arc`. A [`Scratch`] is `Send` but not `Sync`: give each worker thread its own and
//! reuse it. Shared mutable state is internally synchronised: the engine's interner, shape
//! table, native registry and `$eval` cache, the process-wide signature table of registered
//! functions and the list of live engines; per-thread caches (shape transitions, stack bounds,
//! `$toMillis` pictures) are pure caches. `$random` draws from a per-evaluation stream. No lock is
//! held while a registered native function, `$eval`'d code or a regex callback runs, so a thread
//! blocked in one never delays the others. See `docs/thread-safety.md` (contract, locks,
//! requirements and their tests) and `docs/memory-and-threads.md`.
//!
//! ## Cargo features
//!
//! * `serde_json` (default): `evaluate_serde*`, `evaluate_owned`, `Bindings::set`,
//!   `Value::to_serde` and `serde::Serialize` for [`Value`].
//! * `cranelift` (off; needs Rust 1.97): native kernels for numeric loops, enabled per
//!   expression with [`CompileOptions::with_cranelift`]; without the feature the option is
//!   accepted and ignored. [`Expression::explain`] lists the compiled kernels.
//! * `conformance-tests`: a test switch, not for users: it enables this crate's adapter in the conformance
//!   runner and benchmark harness (`cargo test --features conformance-tests --test conformance` runs the
//!   official suite; without it that target runs only the runner's self-tests). It adds no API.
//!
//! The supported surface is what is re-exported at the crate root plus [`api`], [`error`] and
//! the value types of [`runtime`]. The compiler's modules (`parser`, `ir`, `compile`, ...) are
//! crate-private.
#![deny(unsafe_op_in_unsafe_fn)]
#![warn(clippy::undocumented_unsafe_blocks)]

pub(crate) mod analysis;
pub mod api;
pub(crate) mod ast;
pub(crate) mod compile;
pub mod error;
pub(crate) mod ir;
// unstable helpers for this crate's own tests and tools (owned data only, no stability promise)
#[doc(hidden)]
#[path = "private.rs"]
pub mod __private;
// crate-private: its kernels' `run` functions rely on invariants only `compile` upholds
#[cfg(feature = "cranelift")]
pub(crate) mod jit;
pub(crate) mod lexer;
pub(crate) mod optimizer;
pub(crate) mod parser;
pub mod runtime;

pub use api::{Bindings, CompileOptions, Document, Engine, EngineStats, Expression, Limits, Scratch, Value};
pub use api::{Ctx, NativeFn, NativeFnPtr};
pub use error::JsonataError;
pub use runtime::json::JsonOptions;
pub use runtime::stack::set_thread_stack_bounds;
