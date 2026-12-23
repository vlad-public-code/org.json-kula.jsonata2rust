# Decisions

The open questions of SPEC section 11 were resolved 2026-11-14 for release 0.1.0 (sections 1-4); later
decisions follow, with dates. Superseded decisions are rewritten in place and say so.

## 1. Minimum supported Rust version and edition

**Edition 2021. MSRV 1.85** (`rust-version = "1.85"` in `Cargo.toml`).

* Verified, not assumed: `cargo +1.85.1 check --lib --locked` succeeds (toolchain installed with
  rustup on the release machine, 2026-11-14). `cargo +1.80.1 check --lib` **fails**: the dependency
  set that `Cargo.lock` resolves (`indexmap 2.14`, `hashbrown 0.17`, reached through
  `serde_json`) uses edition 2024, which needs cargo 1.85. The crate's own code was written
  against 1.80 and uses nothing newer than what 1.85 has; a downstream project that resolves
  older dependency versions may build on older compilers, but that is not tested here.
* Full test and benchmark builds use the toolchain recorded in `docs/benchmarks.md`
  (rustc 1.97.1).
* CI defines an MSRV job (`cargo check --lib --locked` on 1.85.0), a 1.97 check with the `cranelift`
  feature, stable on three operating systems, and nightly Miri. On GitHub every Linux and Windows
  job passes; the macOS jobs run in a separate workflow (`macos.yml`) because hosted macOS runners are
  not always available, and of them only the Cranelift job has run so far, and passed (`docs/test-results.md`). The Linux jobs,
  including both MSRV checks, had also passed in local Linux containers on 2026-12-21. The MSRV covers the library: the dev-dependencies (benchmark
  and comparison crates) need Rust 1.88, so the tests are not built with 1.85.
* Raising the MSRV is a minor-version change while the crate is 0.x.

## 2. Date/time and time zones

**Own implementation**, no `chrono`/`jiff` dependency (`src/runtime/builtins/numeric/datetime.rs`,
ported from jsonata 2.x `datetime.js`: picture-string parser for
`$fromMillis`/`$toMillis`, ISO 8601 handling, `$now`/`$millis`, the XPath `[Y]-[M01]-[D01]`
component syntax, fixed-offset time zones).

Reasons: the JSONata picture-string syntax is XPath F&O 3.1, not strftime or chrono's format, so a
library would only supply calendar arithmetic; the conformance suite passes with the own
implementation; no extra dependency or compile time; behaviour (rounding, year-zero, leap
handling) stays identical to the reference implementation. Named IANA time zones are not
supported (neither are they in the reference implementation, which only takes `+hhmm`/`+hh:mm`
offsets). `$now()`/`$millis()` read one clock value captured per evaluation (SPEC D12).

## 3. Pipeline stages as public API

**Only `explain` is public; the other stages are crate-private.** (Revised 2026-12-19: the public internal
modules let safe code reach a use-after-free.)

* Supported, documented, semver-covered: `Engine` (with `EngineStats`), `Expression` (including
  `Expression::explain`), `Document`, `Scratch`, `Bindings`, `CompileOptions`, `Limits`, `Value`,
  `JsonOptions`, `error::{JsonataError, Result}`, native functions (`NativeFn`, `Ctx`) and
  `set_thread_stack_bounds`.
* `analysis`, `ast`, `compile`, `ir`, `lexer`, `optimizer`, `parser` and the `jit` are `pub(crate)`,
  as are `runtime::{builtins, lambda, path, budget}`, `EngineInner` and the constructors of `Ctx`.
  The value-layer modules `runtime::{arena, ctx, document, json, number, shape, stack, value}` stay
  public because the value types live there; they expose only safe items.
* The crate's own tests and tools reach the parser through `#[doc(hidden)] pub mod __private`
  (`src/private.rs`): `parse(src) -> ParsedExpr` (`to_sexpr`, `optimize`) and an engine-liveness
  probe. It hands out owned data only, so it cannot cause undefined behaviour; it has no stability
  promise. Four `compile_fail` doctests in `src/private.rs` check that the former paths
  (`compile::eval::compile_program`, `runtime::lambda::Frame::new`, `parser::parse`,
  `api::EngineInner::new`) no longer compile from outside.
* Rationale: a compiler IR is the part most likely to change while optimisations are added, and
  several internal constructors rely on invariants only the compiler upholds.

## 4. Crate name and licence

* **Name**: `jsonata2rust`, kept (it matches the sibling projects `JSonata2Java` and
  `jsonata2js`). The crate is a closure compiler, not a source translator, so the name describes
  the family rather than the mechanism. The `jsonata` and `jsonata-core` names on crates.io are
  taken by the other implementations. Not yet published; availability of the name on crates.io
  has not been checked (the release work ran offline).
* **Licence**: MIT (`license = "MIT"`, `LICENSE`). The vendored official test suite under
  `tests/test-suite` keeps its upstream licence (MIT, Copyright IBM Corp.), in
  `tests/test-suite/LICENSE` and stated in `LICENSE`; it is test data and is not compiled into the
  library. The parser, the error catalogue and the date/time, `$formatNumber` and signature code are
  ports of jsonata-js (MIT), credited in `LICENSE` and the module docs. The benchmark dev-dependencies
  (`jsonata`, `jsonata-core`, criterion) are not part of the published library.

## 5. Other decisions taken during release polish

* **Packaging**: `Cargo.toml` `exclude` drops `benches/results/` (raw benchmark outputs, 4.6 MB, described in
  `benches/results/README.md`; the documents cite them by their repository path),
  `benches/ports/` (JS/Java harnesses), `scripts/`, `tests/tools/`, `.github/` and `target*/`.
  The vendored test suite (2.3 MB, roughly 0.3 MB compressed) **stays in the package** so that
  `cargo test --features conformance-tests --test conformance` works from a published crate and the
  conformance claim is verifiable by users.
* **`Engine::register_function` leaks** each *new* registration (144 bytes, 8,617 bytes with a
  signature, measured 2026-12-20) because registered functions are `&'static` (referenced from
  compiled closures and function values). Fixing it needs a reference-counted native-function
  handle in the compiler and the value layer, an API change. Mitigation shipped: registering the
  same function under the same name and signature again is detected and free; the leak is
  documented on the method, in the README and in `docs/memory-and-threads.md`. Planned for 0.2.
* **Limits** (superseding the 2026-11-14 decision to check the arena only at lambda calls): with
  any depth, time or arena limit set, the guards run before and after every plan node and at every
  lambda call; the arena itself refuses to grow past `max_arena_bytes` (bumpalo's allocation limit,
  its failure caught and reported as `D1014`), so one built-in cannot exceed it either; time is also
  polled inside the long-running built-ins and the data walkers. The optimizer's fusions and the
  Cranelift kernels are switched off when limits are set, because their loops have no guard points.
  Without limits the checks are not compiled in.
* **Native stack**: a fixed 2,800-call cap on non-tail lambda recursion (`D1011`), plus a
  remaining-stack check (160 KiB reserve) at calls and nesting constructs and in the data-recursive
  walkers, using the thread's real stack bounds on Windows, Linux, Android and macOS, and on FreeBSD,
  DragonFly and NetBSD (not compiled yet). Elsewhere the guard assumes 1 MiB below the first
  evaluation on the thread; `set_thread_stack_bounds` (an `unsafe fn`, because the guards trust what
  it pins) declares the bounds.

## Security and memory decisions (2026-12-19 to 2026-12-20)

* **Untrusted presets**: `Limits::untrusted()` (1,000 ms, depth 1,000, 64 MiB arena, 1,000,000
  items per sequence, `$eval` source 64 KiB) and `CompileOptions::untrusted()` (those limits, no
  Cranelift, expression text up to 64 KiB, `S0219` above). Presets rather than secure defaults,
  because the defaults keep the reference implementation's behaviour and the fastest code for
  trusted expressions; SECURITY.md and the README say to start from the preset for untrusted text.
  The JIT is out of scope for untrusted expressions (W^X was verified; a second layer of defence
  was not added).
* **Hidden modules crate-private**: see section 3.
* **In-place accumulator extension**: `$acc & x`, `$append($acc, x)` and
  `[$acc, x]` in a loop copied the whole accumulator each step (quadratic: 20,000 steps took 331 MB
  to 5.3 GB). The arena now extends its most recent string or array buffer in place when the left
  operand is exactly that buffer; older versions are never modified, so values stay immutable.
  This needed `unsafe` (writes into the spare capacity behind a live slice); the soundness argument
  is in the `arena.rs` module docs and was audited by reading. A safe alternative (rope or chunked
  accumulators) would have changed the value model the whole runtime and the JIT read.
* **`Document::shrink_to_fit` is opt-in**: compacting every document into an exact-size arena
  gave 3.35x -> 2.65x of the text, but made ingest about 60% slower (10 MB: 32-34 ms -> 53 ms); the
  rule for these changes was no default change costing more than 10%. Long-lived documents can call
  it.
* **Scratch retention**: a `Scratch` releases outlier capacity by itself (more than 1 MiB and more
  than four times what the last 16 evaluations used); `with_retain_limit` and `shrink_to` give
  explicit control.
* **Not done, recorded for a later version**: deduplicating short strings at ingest costs a
  hash per string on the sensitive ingest path; shrinking `StrBox` to 16 bytes changes the layout the
  JIT reads; both want a `ParseOptions` API); comparing `serde_json` strings without a 24-byte
  header per read (needs new comparison paths in the value layer; the cost is bounded per
  evaluation); the registration leak above (an API change). One executable-memory finalize per
  expression instead of per kernel was done on 2026-12-21, see below.
* **One Cranelift code image per expression** (2026-12-21): kernels hold a late-bound
  entry (`Arc<AtomicPtr>`, set once by `Jit::finish` after the single `finalize_definitions`),
  rather than a second construction pass that would rebuild every fused closure after
  finalization. Cost: one acquire load and a null test per kernel *call* (not per element), not
  measurable in the A/B run. An unset entry means deopt, so a finalization failure or a panic in
  code generation falls back to the closures for the whole expression (before, kernels built
  before the failure kept running natively). Gain: executable pages per expression (family
  fixture 38 -> 6); compile time unchanged within noise.
* **fancy-regex upgraded from 0.14.0 to 0.21.0** (2026-12-21). It was
  first kept at 0.14 because an upgrade could change the translated regex behaviour that the
  conformance suite checks. Checked before accepting it: the JS-to-Rust translation
  (`translate_js_pattern`) never emits the syntax newer versions give a meaning to (`\N`, `\R`,
  `\O`, `\g<..>`, `(?~..)`, Oniguruma mode is off; identity escapes are emitted as plain letters),
  the official suite stays 1,686 / 1,686 in both modes, and the regex and string benchmarks did not
  regress (three interleaved rounds: `regex/*` 5 to 7% faster, `string/*` within noise). 0.21.0
  needs Rust 1.66 (below the crate's 1.85), is not yanked, and shares `regex-automata` /
  `regex-syntax` with `regex` 1.13 (one copy of each in `Cargo.lock`; `jsonata-core` already used
  0.21, so the lock file now has a single fancy-regex). Behaviour changes inherited from the
  upstream fixes: positive lookaheads are atomic (as in JS), and backreference / conditional
  corner cases that 0.14 got wrong now follow PCRE. `delegate_dfa_size_limit` now bounds the lazy
  DFA cache as documented (0.14 forwarded it to another option).

## Opt-in Cranelift kernels (2026-12-19)

* **What**: feature `cranelift` (off by default; Cranelift 0.138, needs Rust 1.97) plus `CompileOptions::with_cranelift(true)`. Without the
  feature the flag is ignored; `explain()` lists the compiled sites. Skipped when limits are configured.
* **Scope**: *kernels* only, not a second compiler: native loops for aggregates over field chains (`$sum(a.b.c)`, `$sum(a.b.(c*d))`), counting filters
  (`$count(x[pred])`), and lambda bodies of `$map` / `$filter` / `$reduce`. Expressions are the numeric / boolean / field subset.
* **Exactness**: kernels never allocate, write only caller-provided buffers and their inline caches, and report *deopt* on anything unusual (foreign nodes, array-valued fields, non-finite
  numbers, type errors); the existing Rust code for the same site then reruns, so results and error codes are the closure path's.
  `tests/jit.rs` compares JIT and closures over ~1,800 expression / input pairs; the official suite runs in JIT mode with `J2R_CRANELIFT=1`.
* **Layout contract**: `Value` is `repr(u8)`, `ArrayData` / `ObjectData` / `StrBox` are `repr(C)`; `jit::layout::probe` checks the offsets against
  live instances before the first kernel and switches the JIT off if they differ.
* **Why**: native kernels give large gains on numeric loops that closures cannot reach (up to 7.7x over the closures on
  `hof/reduce`), at the cost of compile time (about 0.4 to 1.5 ms per expression with kernels) and executable memory, so
  the option is opt-in. Geometric mean against `jsonata-core` 2.3.4 with closures only: 7.06x on 2026-12-19, 6.97x on
  2026-12-20, 7.36x in the run of 2026-12-21 after the regression fixes of perf-log entry 7, 8.55x after the path kernel
  of entry 9; with the kernels 10.55x (2026-12-20: 10.65x; 2026-12-21: 10.96x, then 12.52x). Gains concentrate on numeric
  loops (large/*, hof/*, orders/aggregate); string / regex / allocation-bound cases are unchanged.
