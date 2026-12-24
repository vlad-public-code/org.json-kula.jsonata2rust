# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/) (0.x: the public API may still change between minor versions).

## [0.1.1] - 2026-12-24

### Added

- `Expression::evaluate_owned(&doc, &mut scratch)` and
  `Expression::evaluate_serde_owned(&json, &mut scratch)` (feature `serde_json`): evaluate and
  return `Result<Option<serde_json::Value>>`, an owned result that borrows neither the expression,
  the input nor the scratch (`None` is JSONata `undefined`). The conversion is `Value::to_serde`
  (integral numbers as JSON integers, function and regex values as `""`); a result that shares
  sub-values stops with `D1015` past `MAX_SERDE_NODES` nodes, or past `Limits::max_arena_bytes`
  nodes when the expression has that limit. Tests in `tests/owned.rs`.

### Documentation

- The result of `evaluate`, `evaluate_serde` and the `evaluate_*with*` methods borrows the
  **expression** as well as the input and the scratch: the expression owns the constants (string
  literals, regexes) and the compiled code that function values point to, and a result can point
  straight into them, which keeps steady-state evaluation free of copies with lifetimes the borrow
  checker enforces. The previous text said that only the input and the scratch are borrowed. The
  borrow of the expression is shared, so repeated and concurrent evaluation are unaffected, but
  `engine.compile(..)?.evaluate(&doc, &mut scratch)?` in one statement cannot keep its result
  (`E0716`): bind the expression with `let` first, or use `evaluate_owned`,
  `evaluate_serde_owned`, `evaluate_json` or `evaluate_to_writer`, whose results borrow nothing.
  Updated in the README, the crate and `Expression` docs, `SPEC.md`, `docs/design.md`,
  `docs/value-layer.md`, `docs/memory-and-threads.md` and `docs/thread-safety.md`; doc tests show
  the `let` form, the `compile_fail` of the one-statement form and a function that returns an
  owned result.

### Project

- `.github/workflows/publish.yml` publishes to crates.io through Trusted Publishing when a release is
  published in GitHub, after checking the tag, the CHANGELOG section and the CI result of the commit;
  `docs/releasing.md` describes the setup and the steps.

## [0.1.0] - 2026-12-24

First release. The entries below describe the state of the release, not a history of the
development snapshots (that history is in `docs/perf-log.md` and `docs/decisions.md`).

### Language and runtime

- JSONata 2.x compiled to native closures: lexer and parser (a port of jsonata-js `parser.js`),
  optimizer, analyser, IR and closure compiler; full language (paths, wildcards, descendants,
  parent, predicates, context and index binding, group-by, order-by, transform, lambdas, tail calls
  without native stack growth, partial application, regex literals, `$eval`) and the complete
  built-in library, including date/time and `$formatNumber` ported from jsonata-js.
- Value layer: 16-byte `Copy` `Value` (`#[non_exhaustive]`), per-evaluation bump arena, interned
  keys, object shapes with inline caches, JSON ingest into `Document`, serialisation
  (`write_json`, `to_json_string`, `to_serde`, `serde::Serialize`).
- Two input kinds on one runtime: `Document` and in-place `serde_json::Value`.
- Specialised evaluation paths, each checked against the generic reference compiler
  (`tests/differential.rs`): fused aggregates and group-by, constant-key object construction,
  key-sorted order-by, inline operator operands and a single-pass kernel for plain field paths
  (`a.b.c`, `a.b[x > 1].c`, `a[0].b`: depth first into one output vector, no per-step sequences;
  not used under limits).
- Regular expressions: JS patterns translated for `regex` 1 (linear time) or, when they need
  back-references or look-around, `fancy-regex` 0.21; compiled programs limited to 1 MiB. A regex
  literal that does not compile is `S0301` with a message naming the cause ("Regular expression is
  too large ..." or "Regular expression failed to compile (...)"); the empty literal `//` keeps the
  reference message.
- Opt-in Cranelift kernels: cargo feature `cranelift` (Rust 1.97) plus
  `CompileOptions::with_cranelift(true)`. Aggregates over field chains, counting filters and the
  lambda bodies of `$map` / `$filter` / `$reduce` over numbers and fields run as machine code;
  anything else deoptimises to the closures, so results and error codes do not change. Not used
  when limits are set. At most 64 kernels per expression; about 9 KB of heap per JIT expression;
  all kernels of an expression are finalized once into one code image that shares executable pages.

### Public API

- `Engine` (`compile`, `compile_with`, `parse_json`, `register_function`, `stats`), `Expression`
  (`evaluate`, `evaluate_serde`, `evaluate_with`, `evaluate_json`, `evaluate_to_writer`, `bindings`,
  `explain`), `Document` (`shrink_to_fit`), `Scratch` (`with_capacity`, `with_retain_limit`,
  `shrink_to`), `Bindings` (`set`, `set_function`), `CompileOptions` and `Limits` with builders and
  the `untrusted()` presets, `JsonOptions` (`with_max_bytes`), `Value::to_json_string_limited` /
  `write_json_limited`, `EngineStats`, `NativeFn` / `Ctx` for host functions,
  `unsafe fn set_thread_stack_bounds`.
- `RegexData` (the payload of `Value::Regex`) exposes `source()`, `flags()`, `is_match()` and
  `from_js()`; the regex engines behind it (`regex`, `fancy-regex`) are not part of the API.
- The compiler's modules (`parser`, `ast`, `analysis`, `ir`, `compile`, `jit`, ...) are
  crate-private; tests and tools use the hidden, unstable `__private` facade.

### Limits and hardening

- `Limits`: `max_depth`, `timeout_ms`, `max_arena_bytes` (`D1014`), `max_sequence` (`D2015`),
  `max_eval_source_bytes` (`D3120`), `hard_arena_bytes`. With a depth, time or arena limit, the
  checks run before and after every plan node and at every lambda call, the arena refuses to grow
  past the limit (so a single built-in cannot exceed it), time is polled inside long-running
  built-ins and data walkers, and the optimizer's fusions and the Cranelift kernels are off.
  `CompileOptions::max_source_bytes` (`S0219`).
- Caps that apply without limits: non-tail recursion 2,800 calls (`D1011`), a native-stack guard
  (`D1011` before the stack runs out, on Windows, Linux, Android, macOS and the BSDs; 1 MiB fallback
  elsewhere), expression nesting 400 levels (`S0218`), ranges 1e7 items (`D2014`), string results
  512 MiB (`D1015`), picture strings 4 KiB (`D1017`), Roman numerals (`D1016`), `$eval` nesting 256
  (`D1011`) and source 1 MiB (`D3120`), JSON input nesting 256 (`J0001`), error-message arguments
  1 KiB, engine shape and symbol tables, 4,096 shapes created during evaluation, and the `$eval`
  cache (256 entries, about 4 MiB, LRU).
- String hashing of input data uses a per-engine random key; `$random` / `$shuffle` use a
  per-evaluation stream seeded from the OS (not cryptographic).
- An expression evaluated against a `Document` of another `Engine` fails with `D1040`.
- `SECURITY.md`: threat model and guidance for untrusted expressions.

### Thread safety

- `Engine`, `Expression`, `Document`, `Bindings` and results (`Value`) are `Send + Sync`;
  `Scratch` is `Send` but not `Sync`; `Ctx` is neither (compile-fail doc tests show the rejected
  programs). The contract, every lock with what it protects and how long it is held, and the
  numbered requirements are in `docs/thread-safety.md`.
- No lock is held while a registered native, `$eval`'d code or a regex callback runs, or across an
  evaluation step: a thread blocked inside a native, or in a long evaluation, does not delay other
  threads' compile, ingest, evaluation (of the same expression too), `$eval` or
  `register_function`; natives may re-enter the engine.
- `register_function` publishes the new native generation with release ordering and `$eval` reads
  it with acquire ordering, so a `$eval` that observes a re-registration also resolves the new
  function (on weakly ordered CPUs it could otherwise cache the old resolution under the new key).

### Memory

- Steady-state evaluation reuses the `Scratch`; 19 of the 24 expressions of the steady-state memory
  test make no system allocation per evaluation (`docs/memory-and-threads.md`).
- Accumulating with `&`, `$append` or `[$acc, x]` in `$reduce` or recursion extends the arena's
  last buffer in place (linear instead of quadratic); tail calls use no arena memory per iteration;
  group-by over tuple streams reduces per key; temporaries of `$sort`, `$zip`, group-by and order-by
  are arena-backed or counted against `max_arena_bytes`.
- A `Scratch` releases the capacity of an outlier evaluation by itself; per-thread shape caches of
  dropped engines are released; compiled expressions no longer keep the AST and IR.

### Verification

- The official JSONata test suite 2.2.2 (1,686 cases, vendored with its MIT licence) passes in full
  for both input kinds, with and without the Cranelift kernels; runner and adapters for the
  `jsonata` and `jsonata-core` crates (`--features conformance-tests` is required to run the suite against this
  crate).
- Tests: differential (fast paths vs the reference compiler), evaluator, front-end, security,
  regressions, thread-safety stress, the thread-safety requirements (`tests/concurrency.rs`: 60
  cases, incl. threads blocked inside natives while others work), memory with a counting
  allocator, JIT, cross-port.
  Counts and commands: `docs/test-results.md`.
- Benchmarks against `jsonata-core` 2.3.4 (run of 2026-12-21 after perf-log entry 9: 8.55x
  geometric mean with closures, 12.52x with the Cranelift kernels, 31 cases; the family fixture
  10.4x / 12.7x, its reduced variant 13.3x / 13.6x) and the Java and JavaScript ports of this family
  (`docs/benchmarks.md`); performance history in `docs/perf-log.md`.

### Known limitations

- `Engine::register_function` leaks each new registration by design (144 B, 8,617 B with a
  signature); registering the same function again is free. Planned for 0.2.
- `max_sequence` bounds ranges and `$append` only; other sequences are bounded by `max_arena_bytes`.
- Expressions nested deeper than 400 levels are rejected with `S0218`, and the stack check may
  reject them sooner on small threads.
- Non-tail recursion uses about 3.5 KB of native stack per call level; run evaluations on threads
  with at least 2 MiB of stack, more for deep recursion.
- `Document` keeps bumpalo's last chunk (about 3.2x to 4.5x the JSON text); `shrink_to_fit`
  compacts on request.
- Deviations from jsonata-js (lexical `$eval` scope, lone surrogates mapped to U+FDD0, characters
  outside the BMP kept whole by `$split(s, "")` and regex `.`, regex case folding, error positions, a
  few orderings) are listed in `docs/design.md`, section 8.
- Tested on Windows x86_64 and Linux x86_64 (GitHub-hosted CI and locally), locally in Linux
  containers on musl and on aarch64 under QEMU emulation, and the default and Cranelift test sets on macOS
  arm64 (GitHub-hosted); macOS x86_64 and Windows on ARM have not been tested
  (`docs/test-results.md`).
- Minimum supported Rust version 1.85 (1.97 with the `cranelift` feature).
