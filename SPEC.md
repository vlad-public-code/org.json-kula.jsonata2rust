# jsonata2rust — top-level specification

Status: the design specification the crate was built from (draft 2, 2026-11-14), with the statements that the
implementation changed updated for release 0.1.0 (2026-12-20). Where the code and this text differ, the code and
`docs/design.md` win; `docs/decisions.md` records why.

## 1. Purpose

A Rust library that compiles a [JSONata](https://jsonata.org) expression, supplied as a string
at run time, into a tree of native Rust closures, and then evaluates that compiled form
repeatedly against different JSON inputs.

It is the Rust member of the same family as:

- JSonata2Java (jsonata-jvm-compiler) — emits Java source, compiles it with in-process `javac`.
- jsonata2js — emits JavaScript source, loads it with `new Function`.

(Links in the README, "Sibling libraries".)

Rust cannot compile and load source at run time, so the back end here is **closure
compilation**: every decision that can be taken from the expression text alone is taken once,
at compile time, and baked into the closures. At evaluation time there is no AST, no node-type
dispatch, no name lookup and no signature parsing.

### Priorities, in order

1. **Correctness**: observable behaviour identical to the reference `jsonata` JS implementation
   (results, `undefined` vs `null`, sequence flattening, error codes). The acceptance bar is
   passing all tests of the official JSONata test suite (section 7).
2. **Speed of repeated evaluation** of an already compiled expression. This is the design driver.
3. Predictable memory use during evaluation.

Explicitly *not* priorities: compile time (seconds are acceptable for a pathological expression,
milliseconds expected), binary size, and compatibility with `serde_json::Value` as the internal
value type.

### Non-goals

- Build-time translation to Rust source (proc macro / `build.rs`). The IR is designed so a source
  emitter could be added later, but it is out of scope.
- JIT to machine code by default, LLVM or WASM emission. (Opt-in Cranelift *kernels* for a few numeric loop
  shapes exist behind the `cranelift` cargo feature and `CompileOptions::with_cranelift(true)`; see
  `docs/design.md` section 10 and `docs/decisions.md`.)
- Async evaluation. Custom functions are synchronous.
- Byte-identical generated structure with the Java or JS ports. Only behaviour must match.

## 2. Pipeline

```
source text
  └─ Lexer / Parser ──────────► AST            (port of the Java/JS parser, same error codes)
       └─ Optimizer ───────────► AST            (constant folding, identities, path flattening)
            └─ Analyzer ───────► annotated AST  (scopes, slots, static kinds, purity, tuple need)
                 └─ Lowering ──► IR ("plan")    (explicit, specialised operations)
                      └─ Closure compiler ────► Expression (immutable, Send + Sync)

Expression + (Document | serde_json::Value) + Scratch ──► evaluate ──► Value (borrowed) ──► JSON bytes / serde
```

Everything left of `Expression` runs once per expression. The AST and IR are dropped after
compilation; `explain()` prints the closure plan the compiler recorded.

## 3. Architectural decisions

Each decision states what is chosen and why. Decisions marked **(measure)** are optimisations
that must be justified by a benchmark before they stay; the Java and JS ports both recorded
optimisations that looked obvious and measured slower.

### D1. Own value model, not `serde_json::Value`

`serde_json::Value` has no `undefined`, no sequence flags, no function or regex values, and its
object lookup is a string-keyed map. The library defines its own `Value<'a>`:

- 16 bytes, `Copy`, a tag plus either an inline scalar or a thin pointer.
- Variants: `Undefined`, `Null`, `Bool`, `Number(f64)`, `String`, `Array`, `Object`, `Function`,
  `Regex`.
- Numbers are `f64` only, as in the reference implementation.
- Arrays carry header flags: *sequence* (result of path navigation, subject to flattening and
  singleton collapse), *keep-singleton* (`[]` suffix), *constructed* (`[...]` literal).
- Strings carry their byte length and an *is-ASCII* flag, so `$length`, `$substring` and friends
  (which count Unicode code points) are O(1) indexing on ASCII text.

A caller's `serde_json::Value` can be evaluated in place through two extra *foreign* variants
(D17); it is never the representation the runtime creates.

### D2. Arena allocation, no reference counting

All values created during one evaluation are bump-allocated in a per-evaluation arena.

- No `Rc`/`Arc` increments, no per-value `Drop`, no free-list traffic on the hot path.
- Values are plain borrowed references, so passing and copying them is free.
- The arena lives in a caller-owned, reusable `Scratch`. Resetting it between evaluations is a
  pointer reset. Goal: steady-state evaluation performs no system allocation. As built: 19 of the 24
  expressions of the steady-state memory test make none; group-by, order-by, transforms, `$string` of a
  number and `$fromMillis` make a small constant number (`docs/memory-and-threads.md`, section 2a).
- Input documents live in their own arena inside `Document` and are never copied: intermediate
  and result values point straight into the input.

Consequence: the result of `evaluate` borrows the `Document`, the `Scratch` and the `Expression`
(whose constant pool holds the literals, regexes and code a result can point into). The
expression borrow is shared, so repeated and concurrent evaluation is unaffected; only the
`Scratch` is borrowed exclusively. The API offers direct serialisation and owned results
(`evaluate_owned`, `evaluate_serde_owned`, `to_serde`) for callers who need the result to outlive
them (section 4).

### D3. Interned keys, object shapes, inline caches

The JS port's final profile shows the dynamic field read as the largest remaining cost
(`values.js field`, 13% self time), and the Java port measured `ObjectNode.get` at 38% on an
analytical expression. This is the single most valuable thing to make cheap.

- Every object key is interned to a `Symbol` (`u32`) in the `Engine`. Field names in an
  expression are interned at compile time, document keys at ingest.
- Every object references a `Shape`: the ordered list of its keys. Objects with the same keys in
  the same order share one `Shape`. An object is a shape pointer plus a slice of values.
  Insertion order, which JSONata output must preserve, is the shape's order.
- Each compiled field-access site holds a monomorphic **inline cache**: `(shape id, slot)` packed
  in an `AtomicU64`. Hit: one integer compare and one indexed load. Miss: look the symbol up in
  the shape (small sorted table), then update the cache. Races on the cache are benign.
- Objects that defeat sharing (very many keys, or key sets that never repeat) fall back to a
  *dictionary* representation with a per-object hash index, so the shape table cannot grow
  without bound.
- Object constructors with constant keys (`{"name": ..., "total": ...}`) get their shape at
  compile time; building one is filling slots.

Shapes are part of the value model from the first milestone because retrofitting them is
expensive. The inline cache itself is **(measure)** against a plain per-shape lookup.

### D4. All names resolved at compile time

- Variables (`$x`) become indices into a flat frame of slots. No environment map exists at run
  time.
- Lambdas capture by copying the values they close over into a closure record. A variable gets a
  heap cell only if the analyzer proves it is both captured and rebound after capture.
- External bindings (`$name` not defined in the expression) become numbered binding slots of the
  expression. `Bindings` (from `expr.bindings()` or `Bindings::new()`) holds named values; they are
  matched to the expression's slots by name at the start of each evaluation, and a name the
  expression does not use is ignored.
- Built-in functions that are not shadowed resolve to direct function pointers. Arity and
  signature are checked at compile time where argument kinds are known, and the per-call
  signature check is omitted when it is statically satisfied.
- A user binding that shadows a built-in is honoured, as in the JS port; the direct call is used
  only when the analyzer proves no shadowing is possible. If bindings may shadow built-ins at
  evaluation time, the site compiles to "check slot, else direct call".

### D5. Two evaluation protocols per node: value and stream

Every IR node can be compiled in two modes:

- **value mode**: returns one `Value` (materialises a sequence if the result is one);
- **stream mode**: pushes each result item into a sink and never builds an array.

The closure compiler picks the mode from the consumer. `$sum(orders.price)`,
`$count(x[cond])`, `$exists(...)`, predicates feeding the next path step, `$join`, array
constructors and serialisation all consume streams, so intermediate sequences are only
materialised when a value is actually stored or returned. Sinks can stop early (`$exists`,
`[0]`, `$single`).

### D6. Tuple streams are opt-in

`%` (parent), `@$x` (context binding), `#$i` (index binding) and positional predicates after a
navigation step require evaluating a path as a stream of tuples. The JS port measured this
representation at up to 9x slower than plain values when used unconditionally.

The analyzer decides per path whether tuples are observable. Paths where they are not — the
great majority — compile to plain value/stream mode. Where possible, parent references are
resolved at compile time to a slot captured by an enclosing step (the Java port's approach)
rather than carried in tuples.

### D7. Static kind inference drives specialisation

The analyzer assigns each node a conservative static kind (number, string, boolean, object,
array, function, "never a sequence", "never undefined", unknown). The closure compiler uses it to
select a specialised closure:

- arithmetic and comparison without type checks when operand kinds are proven;
- predicate classification: boolean filter vs numeric index vs unknown, decided at compile time;
- `&` chains flattened to one n-ary concatenation that sizes its buffer once;
- conditionals on proven booleans skip the truthiness routine.

Where kinds are unknown, the generic closure with full JSONata coercion and error behaviour is
used. Specialisation never changes results or error codes.

### D8. Operand fusion to cut indirect calls

A closure tree costs one indirect call per node. To reduce it, the common leaf operands — field
of the context item, variable slot, constant — are folded into their parent: `price * quantity`
or `level = "senior"` is one closure, not three. These combinations are generated by macro over
(operator × operand kind). Runs of field steps (`a.b.c`) may be fused into one closure
**(measure)** — the JS port tried this and reverted it.

### D9. Fused aggregates and shared scans

Ported from the Java translator, where they were the largest measured wins:

- `$sum`/`$count`/`$max`/`$min`/`$average`/`$exists` over a path or a filtered path compile to a
  single loop with no intermediate sequence.
- **Scan fusion**: when a block binds a sequence once and aggregates over it several times
  (`$sum($e.salary)`, `$count($e[level = "senior"])`, ...), the group is rewritten to one pass
  that reads each distinct field once per element and feeds every accumulator. The same
  restrictions as in the Java port apply (not under a lambda, conditional branch or short-circuit
  operand; variable bound exactly once; group large enough to pay off). **(measure)**

### D10. Everything constant is prepared at compile time

- Constant sub-expressions, including calls to pure built-ins with constant arguments, are
  evaluated once into a constant arena owned by the `Expression`. Operations that could raise a
  run-time error (division by zero, failing casts) are not folded.
- Regex literals are compiled once.
- Constant picture strings for `$formatNumber`, `$formatInteger`, `$fromMillis`, `$toMillis` are
  parsed once.
- Sort (`^(...)`) compiles its key extractors and comparator; keys are computed once per element.
- Group-by (`{...}`) with a constant-shaped value part reuses a pre-built shape.

### D11. Input and output boundaries

- `Document` is the ingested form of a JSON input: parsed directly from bytes or `&str` into the
  arena representation with interned keys and shapes, with no intermediate tree. Ingest keeps a
  per-thread cache of shape transitions so steady-state ingest takes no lock on the `Engine`.
- A `Document` is immutable, `Send + Sync`, and can be evaluated by many expressions on many
  threads at once.
- A caller's existing `serde_json::Value` is the second supported input, evaluated in place
  without ingest (D17).
- Results can be written straight to an `io::Write` as JSON without building an owned tree, be
  converted to an owned `serde_json::Value`, and implement `serde::Serialize`.

### D12. Concurrency model

- `Engine`: owns the interner, shape table, built-in registry and `$eval` cache. `Send + Sync`.
- `Expression`: immutable after compilation, `Send + Sync`, shared by reference or `Arc`.
- `Scratch`: per-thread mutable state (arena, frame stack, sort buffers). Not shared. Reused
  across evaluations.
- Global state is limited to synchronised registries and per-thread caches: the engine-id counter and the
  list of live engines, the signature table of registered functions, and per-thread caches of shape
  transitions, stack bounds, the walk-time budget and `$toMillis` picture plans
  (`docs/memory-and-threads.md`, section 1). `$now()`/`$millis()` read a clock value captured once per
  evaluation; `$random` uses a per-evaluation stream.
- Non-blocking: locks guard only bounded table work (interner, shape table, native registry,
  `$eval` cache lookups, the signature table) and are never held while a registered native,
  `$eval`'d code or a regex callback runs, or across an evaluation step, so a blocked or long
  evaluation never delays another thread. The contract, the list of locks and the numbered
  requirements with their tests are in `docs/thread-safety.md` (`tests/concurrency.rs`).

### D13. Errors

- JSONata error codes are preserved exactly (`S0xxx` parse, `T0xxx`/`T1xxx`/`T2xxx` type,
  `D1xxx`/`D2xxx`/`D3xxx` dynamic, `U1001` resource), with source position captured at compile
  time.
- The result type is `Result<Value, Box<JsonataError>>` (`error::Result`) so the success path stays
  small and the error path costs nothing until taken.
- Codes of this crate beyond the reference catalogue: `S0218` (nesting), `S0219` (source too long),
  `D1014` (arena limit), `D1015` (string result too large), `D1016` (Roman numeral too large), `D1017`
  (picture string too long), `D1040` (document from another engine), `J0001` (host I/O); `D2015` is
  the `max_sequence` limit, `D2014` the fixed range cap of 1e7 items (README, "Errors").

### D14. Lambdas, recursion, limits

- Lambdas are closure records; calls with a statically known target and arity are direct.
- Tail calls are identified at compile time and run through a trampoline, so tail-recursive
  JSONata functions do not grow the native stack.
- Optional limits (`Limits`): evaluation depth, wall-clock timeout, arena bytes, sequence length.
  When no depth, time or arena limit is configured the checks are not compiled in at all; when one
  is, they run before and after every plan node and at every lambda call (time is also checked inside
  the long-running built-ins), and the optimizer's fusions and the Cranelift kernels are not used.
  `max_sequence` (`D2015`) is checked where sequences are built and changes nothing else. Independent
  of limits: non-tail recursion stops at 2,800 calls and a native-stack guard raises `D1011` before the
  thread's stack runs out (README, "Limits").

### D15. Regular expressions

JSONata regex semantics are JavaScript's. Each literal is compiled with the `regex` crate when it
stays within that crate's feature set (linear-time matching) and with `fancy-regex` when it needs
backreferences or look-around. The choice is made per literal at compile time. The regex cases
of the conformance suite are the acceptance gate (also for upgrading `fancy-regex`: 0.14 -> 0.21 on
2026-12-21 kept 1,686 / 1,686). A compiled program is limited to 1 MiB; a literal that does not
compile is `S0301` with a message naming the cause.

### D16. `unsafe` policy

`unsafe` is used for four things only: lifetimes that the borrow checker cannot express
(self-referential documents, constants owned by a compiled expression, records in an evaluation
arena), `Send`/`Sync` for types holding such pointers, in-place extension of the arena's last string
or array, and FFI (the stack-bounds query and the optional Cranelift kernels). Every site carries a `// SAFETY:` comment; the crate root denies
`unsafe_op_in_unsafe_fn` and warns on `clippy::undocumented_unsafe_blocks`. The complete list
with the invariant of each site is in `docs/value-layer.md` section 6:

- runtime: `arena.rs` (`Send` for `Arena`, the extendable tails of `&`/`$append` accumulators),
  `shape.rs` (shape table pointers), `document.rs` (self-referential root, `Sync`, `shrink_to_fit`),
  `ctx.rs` (OS stack-bounds FFI), `stack.rs` (`unsafe fn set_thread_stack_bounds`, a contract only).
  `value.rs`, `json.rs`, `number.rs`, `budget.rs`, `path`, `lambda` and the built-ins have no
  `unsafe` outside unit tests.
- compiler: `compile/mod.rs` (`extend`, `Pool`), `compile/call.rs` (`Closure`, the reusable frame,
  pending tail calls, comparator specs), `compile/eval.rs` (`EvalBinding`, cached `$eval` code), `compile/fastpath.rs`
  (`ObjFast`), `compile/fuse.rs` (calls into JIT kernels). The lexer, parser, analyzer,
  optimizer and IR lowering are safe Rust.
- `jit` (only with the `cranelift` feature): function-pointer transmutes and calls of generated
  code, `extern "C"` helpers called by it, the layout probe, code-memory release.

Miri covered the runtime and the closure compiler through the unit tests and `tests/threads.rs`
(iteration counts shrink under `cfg!(miri)`) on 2026-11-14: documents, shapes and the transition cache,
closures with frame reuse (`spare`), `$eval` entries and `Pool` constants. The CI Miri job runs the
runtime unit tests (incl. the extendable arena tails: `runtime::arena::tests`) and `tests/threads.rs`;
the other `unsafe` added later (pending tail calls, `shrink_to_fit`) was audited by reading. The JIT cannot run
under Miri (generated code); its kernels are checked against the closures by differential tests
(`tests/jit.rs`).

### D17. Two input kinds: `Document` and `serde_json::Value`

Both are first-class inputs to the same compiled `Expression`. There is one runtime, not two.

- `Value` has two additional variants, `ForeignObject` and `ForeignArray`, each a borrowed
  pointer to a node inside the caller's `serde_json::Value`. Nothing is converted up front: the
  cost is proportional to the part of the input the expression touches, not to its size.
- Foreign scalars are turned into native values at the moment they are read. Numbers become
  `f64`; strings become a native string header that points at the caller's bytes instead of
  containing them, so no text is copied. The is-ASCII flag of such a string is computed on first
  use.
- The differences are contained in the value layer's accessors (field read, item iteration,
  length, index, equality, serialisation). Closures call those accessors and are otherwise
  unaware of the input kind.
- A field read on a `ForeignObject` skips the inline cache and does a string-keyed map lookup,
  using the field name kept alongside the interned symbol. This is the slower path; everything
  the expression itself constructs is native and keeps shapes and inline caches.
- Results may contain foreign nodes (for example `orders[0]` returns a pointer into the input).
  Serialisation and owned conversion handle them transparently.
- Limits inherited from `serde_json`: key order in output is whatever the caller's map yields
  (sorted unless their build enables `preserve_order`), and numbers beyond `f64` precision are
  rounded as in the reference implementation.

Guidance for callers: use `Document` when the input arrives as bytes, is evaluated by several
expressions, or is scanned heavily (large arrays of similar objects). Use `serde_json::Value`
when one is already in hand, or when the expression reads a small part of a large input.

`serde_json` support sits behind a feature that is on by default.

## 4. Public API (sketch)

```rust
let engine = Engine::new();

// Once per expression. May be slow.
let expr: Expression = engine.compile("$sum(orders.(price * quantity))")?;

// Once per input document.
let doc: Document = engine.parse_json(bytes)?;

// Once per thread, reused.
let mut scratch = Scratch::new();

// Hot path.
let out: Value<'_> = expr.evaluate(&doc, &mut scratch)?;
out.write_json(&mut writer)?;          // or out.to_json_string() / out.to_serde(); expr.evaluate_to_writer(.., JsonOptions) caps the output
let owned: Option<serde_json::Value> = expr.evaluate_owned(&doc, &mut scratch)?; // borrows nothing (None = undefined)

// Alternative input: a serde_json::Value the caller already holds. No ingest.
let json: serde_json::Value = /* ... */;
let out: Value<'_> = expr.evaluate_serde(&json, &mut scratch)?;
```

- Bindings: `let mut b = expr.bindings(); b.set("rate", value)?; expr.evaluate_with(&doc, &b, &mut scratch)`.
- Native functions: `engine.register_function("name", "<s-n:s>", fn_ptr)` (a plain function pointer,
  kept for the life of the process) before compiling, so they resolve statically like built-ins;
  per-evaluation function bindings are also allowed through `Bindings::set_function`.
- Limits: `engine.compile_with(src, &CompileOptions::untrusted())` or
  `CompileOptions::new().with_limits(Limits::new().with_timeout_ms(..))`; see the README.
- Convenience one-shot: `expr.evaluate_json(&str) -> Result<String>`.
- Diagnostics: `expr.explain()` returns the closure plan as text, showing which specialisations applied.
- The API as built is documented in the README and on docs.rs; this section is the original sketch.

## 5. Language coverage

Full JSONata 2.x: path navigation, wildcards, descendants, parent, predicates and subscripts,
context and index binding, array and object constructors, group-by, order-by, transform,
conditional, chain, lambdas, partial application, closures, tail recursion, regex literals, and
the complete built-in library (string, numeric, boolean, array, object, date/time, higher-order,
`$eval`, `$error`, `$assert`).

`$eval` compiles at run time through the same pipeline; compiled results are kept in a bounded
cache on the `Engine`.

## 6. Crate layout

One crate, modules as boundaries (as built; only `api`, `error` and `runtime` are public, the rest is
crate-private):

```
src/
  lexer/  parser/  ast/        front end
  optimizer/                   AST rewrites
  analysis/                    scopes, slots, kinds, purity, tuple need
  ir/                          plan nodes, lowering
  compile/                     closure compiler, fusion, fast paths, $eval, call/trampoline
  jit/                         optional Cranelift kernels (feature `cranelift`)
  runtime/
    value.rs arena.rs shape.rs value model
    document.rs json.rs        JSON ingest and serialisation
    ctx.rs stack.rs budget.rs  evaluation context, native-stack guard, walk budget
    path/                      value-mode, stream-mode and tuple-mode steps
    builtins/                  string, numeric, datetime, regex, collections, hof, codec
    lambda/                    signatures, function values
  api.rs  error.rs
tests/     conformance runner, differential, evaluator, security, memory, threads, JIT, ...
benches/   comparison harness (criterion) and raw results
```

## 7. Verification

- **Conformance (mandatory)**: the implementation must pass **every** case of the official
  JSONata test suite of jsonata-js, `test/test-suite` (jsonata 2.2.2: 102 groups,
  1,291 case files, 28 shared datasets). No case may be skipped, excluded or marked as an
  expected failure; a release with a failing case is not conformant.
  - The suite is vendored unmodified into this repository (`tests/test-suite/`), so upstream
    updates are a plain file copy and the vendored jsonata version is recorded.
  - The runner follows `TESTSUITE.md` and mirrors the resolution and assertion logic of
    `jsonata/test/run-test-suite.js`: `expr` / `expr-file`, `data` / `dataset`, optional
    `bindings`, `timelimit` and `depth`, and exactly one expected outcome of `result`,
    `undefinedResult`, or `error` / `code` (+ `token`). Error cases must match the error code.
  - It runs with `cargo test --features conformance-tests --test conformance` (the `conformance-tests` switch compiles this
    crate's adapter into the runner; a plain `cargo test` runs only the runner's self-tests) and in CI;
    a failing case fails the build.
  - No optimisation may be merged if it makes any case fail, in either input kind.
- **Differential tests**: every specialised or fused closure is checked against the generic
  closure for the same IR over the value shapes where they could diverge (missing, scalar, array
  root, array-valued field, keep-singleton, numeric and negative indexes). Both existing ports
  rely on this for their fast paths.
- **Input-kind parity**: every conformance case runs twice, once from a `Document` and once from
  a `serde_json::Value`, and the two serialised results must be identical (after key-order
  normalisation where the caller's map is sorted).
- **Cross-port check**: the shared benchmark expression and input must produce byte-identical
  JSON to the Java and JS ports.
- **Round-trip tests** for the value layer (ingest → serialise against `serde_json`, both input kinds,
  `src/runtime/tests.rs`; table-driven, not a property-testing framework) and Miri for `unsafe`.

## 8. Performance method

- The primary benchmark is the fixture already shared by the Java and JS ports (an analytical
  expression of about 200 sub-expressions over a small company dataset), so numbers are
  comparable across the family. Micro-benchmarks cover the shapes it does not: higher-order
  functions, strings, regex, group-by, sort, transform, large arrays.
- Reported separately: compile time, document ingest time, evaluation time, serialisation time.
  Evaluation time is the figure optimised.
- Every benchmark is reported for both input kinds. For `Document` the comparable end-to-end
  figure is ingest + evaluation; for `serde_json::Value` it is evaluation alone.
- Baselines: the two existing Rust implementations (section 8.1), and the Java and JS ports on
  the same machine.
- No numeric target is set in this document; the first milestone that evaluates the benchmark
  fixture establishes the baseline, and each later optimisation records its before/after.
- Each **(measure)** item is adopted only with a recorded gain and removed otherwise.

### 8.1 Required comparison with existing Rust crates

The project ships a reproducible performance comparison against both existing Rust JSONata
implementations, and publishes the results in its documentation:

| Crate | Source | Notes as of 2026-11-14 |
|---|---|---|
| [`jsonata`](https://docs.rs/jsonata/latest/jsonata/) | github.com/johanventer/jsonata-rust | Self-described as incomplete (about 600 of 1,000+ reference tests; no regex, parent operator, context/index binding, sort, transform). Parses with `JsonAta::new(expr, &arena)`, evaluates with `evaluate(Some(input))`, where the input is JSON **text**. |
| [`jsonata-core`](https://crates.io/crates/jsonata-core) | github.com/txjmb/jsonata-core | Version 2.2.14 then (the harness is pinned to 2.3.4 since 2026-12-19), described as a high-performance implementation. |

Rules for the comparison:

- **Location**: `benches/comparison/`, a criterion benchmark with both crates as
  dev-dependencies pinned to exact versions. The versions, the Rust toolchain, the machine and
  the date are printed with every published result. It is not part of the default `cargo test`.
- **Same work**: each crate compiles the expression once, outside the timed region, and is then
  timed on repeated evaluation — the use case this project is designed for. If a crate offers no
  way to reuse a parsed expression, that is stated and its parse cost is reported separately.
- **Same input, fairly accounted**: the crates take input in different forms (`jsonata` takes
  JSON text, so its evaluation includes parsing the input). Two figures are therefore reported
  per crate: *evaluation only*, using each crate's fastest pre-parsed input form where one
  exists, and *end to end* from JSON bytes to JSON bytes. jsonata2rust is reported for both of
  its input kinds.
- **Same answer first**: before timing, the harness asserts that every crate produces the same
  JSON output for the case. A case a crate cannot evaluate, or evaluates differently, is
  excluded for that crate and listed as such in the results — never silently dropped and never
  counted as a win.
- **Cases**: the shared family benchmark fixture, plus the micro-benchmarks of section 8. Because
  `jsonata` lacks parts of the language, a reduced variant of the fixture restricted to what all
  three crates support is included, so there is at least one three-way figure on a realistic
  expression.
- **Reported**: median time per evaluation and evaluations per second for each crate and case,
  the ratio to jsonata2rust, compile time, and peak memory where it can be measured. Raw
  criterion output is kept alongside the summary table.
- **Conformance context**: the results table also states how many official test-suite cases each
  crate passes under the same runner, since speed on a subset is not comparable to speed on the
  full language.
- **Honesty**: cases where another crate is faster are published as measured and become inputs
  to milestone 6.

## 9. Milestones

1. **Skeleton**: crate, conformance runner, benchmark harness, error catalogue.
2. **Front end**: lexer, parser, AST, optimizer — ported from the existing projects.
3. **Value layer**: `Value` including the foreign variants, arena, interner, shapes, `Document`
   ingest, serialisation. Both input kinds work from here on, so no later code assumes one.
4. **Baseline back end**: analyzer with slot resolution, IR, generic closures in value mode.
   Core language passes conformance. First benchmark baseline, including the comparison
   harness against `jsonata` and `jsonata-core` (section 8.1).
5. **Full language**: all built-ins, lambdas and trampoline, tuple-mode paths, group-by, sort,
   transform, `$eval`. Exit criterion: the official test suite passes in full, for both input
   kinds.
6. **Performance**: stream mode, kind-driven specialisation, operand fusion, inline caches,
   fused aggregates, scan fusion — one at a time, each measured, with the official suite
   still passing in full after each.
7. **Release**: API review, documentation including the published comparison results, publish.

## 10. Risks

| Risk | Mitigation |
|---|---|
| Arena lifetimes make the closure types (`for<'a> Fn(...)`) and public API awkward | Settle the signatures in milestone 3 with a spike before building on them; keep lifetimes out of the convenience API |
| Per-evaluation ingest cost (interning, shapes) outweighs the lookup gain on small documents | Measure ingest separately; per-thread transition cache; dictionary fallback |
| Regex behaviour differs from JavaScript in edge cases | Conformance regex cases as gate; document known gaps |
| Fusion gains measured on the JVM and V8 do not carry over to native code | Every fusion is **(measure)**; generic path stays as the reference |
| The foreign variants add a branch to every value accessor and slow the native path | Branch on the tag the accessor already tests; benchmark the `Document` path with and without the foreign variants compiled in |
| A fast path is written against native objects only and misbehaves on foreign input | Input-kind parity run of the whole conformance suite |
| `unsafe` in the value layer | Small surface, Miri, property tests |

## 11. Open questions (resolved)

1. Minimum supported Rust version and edition: edition 2021, MSRV 1.85; the `cranelift` feature needs 1.97.
2. Date/time: own implementation, ported from jsonata.js (`datetime.js`), UTC and fixed offsets only, no
   time-zone database dependency.
3. Pipeline stages: not public. `explain()` is; the parser is reachable only through the hidden,
   unstable `__private` facade used by the crate's tests and tools (`docs/decisions.md`).
4. Crate name `jsonata2rust`, licence MIT (availability of the name on crates.io not yet checked).
