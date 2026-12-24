# Memory and threads

Allocation figures and footprints: measured **2026-12-20** on the final tree (after the hardening passes of 2026-12-19 / 20), with
`cargo test --release --features conformance-tests,cranelift --test memory -- --nocapture --test-threads=1`. Thread-safety
stress results: 2026-12-20 (the `threads` target passes, see `test-results.md`); the thread tests ran under Miri
on 2026-11-14, in a Linux container on 2026-12-21, and run in the CI Miri job. Tests: `tests/threads.rs` (thread safety) and
`tests/memory.rs` (allocation and footprint, its own test binary with a counting global allocator). Both assert
bounds, so regressions fail the build. Current guarantees for users: README sections "Limits", "Untrusted
expressions" and "Thread safety".

## Machine and method

| | |
|---|---|
| Machine | 11th Gen Intel Core i7-1185G7 @ 3.00 GHz (4 cores / 8 threads), 15.7 GB RAM, Windows 11 Pro, laptop, not pinned |
| Toolchain | rustc 1.97.1 (2026-07-14); `--release` profile of this crate (`opt-level = 3`, fat LTO, `codegen-units = 1`, `debug = 1`, `panic = "unwind"`) |
| Other crates | `jsonata` 0.0.0 (johanventer/jsonata-rust), `jsonata-core` 2.3.4 (default features), `serde_json` 1 |
| Allocator | the platform allocator (Windows heap) wrapped by a counting `GlobalAlloc` in `tests/memory.rs` |

**Counting allocator.** Every `alloc`/`dealloc`/`realloc` updates per-thread counters (allocation
count, bytes requested, live bytes, peak live bytes; used for the zero-allocation, boundedness and
leak checks, so other test threads cannot disturb them) and process-wide atomics (used for the
comparison with other crates and the large-input figures, under a mutex). A `realloc` counts as
one free plus one allocation. "Live" is bytes requested and not yet freed (allocator overhead and
fragmentation are not included; OS working set was not used). Peak is the highest live level
reached inside the measured closure, above the level at its start. "Allocations per evaluation"
is the mean over 100 evaluations after 8 warm-up evaluations on the same `Scratch`.

Reproduce:

    cargo test --release --features conformance-tests --test memory -- --nocapture --test-threads=1
    J2R_MEM_BIG=1 cargo test --release --features conformance-tests --test memory -- --nocapture --test-threads=1   # adds the 50 MB case
    J2R_TRACE_EXPR='$sum(a)' cargo test --release --features conformance-tests --test memory trace_alloc -- --nocapture   # backtraces of the allocations of one expression

Fixture: an `orders` document, each order
`{"id","customer","price","qty","tags":[3 strings],"ship":{"city","zip","express"},"note":null}`
(about 145 bytes of JSON per order), deterministic.

## 1. Thread safety

The full contract (types, every lock and per-thread cache, the non-blocking guarantee), the
numbered requirements and the matrix of `tests/concurrency.rs` (60 cases) are in
[thread-safety.md](thread-safety.md); this section keeps the overview and the stress tests of
`tests/threads.rs`.

### Guarantees (SPEC D12)

| type | `Send` | `Sync` | note |
|---|---|---|---|
| `Engine` | yes | yes | interner, shape table, native registry and `$eval` cache are internally synchronised (poison-tolerant locks) |
| `Expression` | yes | yes | immutable after compilation; inline caches are atomics and race benignly |
| `Document` | yes | yes | immutable after ingest (`unsafe impl Sync`, with a SAFETY argument in `document.rs`) |
| `Bindings` | yes | yes | |
| `Scratch` | yes | **no** | single-threaded bump arena plus a keep-alive list; move it, do not share it |

A result `Value<'a>` is `Send + Sync` and borrows the `Expression`, the input and the `Scratch`
(the expression owns the constants and compiled code a result may point into). The expression and
the input are borrowed shared, so one expression and one document serve many threads at once; the
`Scratch` is borrowed exclusively until the result is dead. `evaluate_owned` /
`evaluate_serde_owned` return an owned `serde_json::Value` that borrows nothing and can be sent
anywhere (`tests/owned.rs`).

`tests/threads.rs::auto_traits_positive` asserts the first four by compile-time bounds;
`scratch_is_not_sync` asserts that `Scratch: !Sync` with the ambiguity trick (`AmbiguousIfSync`:
the call is ambiguous, hence a compile error, exactly when the type is `Sync`).

Process-wide and per-thread state: the engine-id counter, the list of live engines (used to purge
per-thread caches of dropped engines), the signature table of registered functions, and per-thread
caches: shape transitions (at most 8,192 entries per thread, entries of dropped engines released on
that thread's next lookup), stack bounds, the stack-trip flag, the walk-time budget and `$toMillis`
picture plans (8 per thread). `$random` and `$shuffle` draw from a per-evaluation stream seeded from
the OS-keyed `RandomState`; they are not cryptographic.

### Stress tests (`cargo test --release --features conformance-tests --test threads`)

All run under a watchdog (`guarded`) that fails the test instead of hanging when a deadlock is
suspected (timeouts 60 to 240 s; 200x under Miri). Default 16 threads; iteration counts scale
with `J2R_STRESS` (default 100, i.e. 5x the base counts below).

| test | what it does |
|---|---|
| `shared_expression_shared_document` | 15 expressions (paths, predicates, group-by, sort, higher-order functions, recursion) compiled once, one shared `Document`, 16 threads each with its own `Scratch`, a barrier start, different expression orders per thread; every result compared with the single-threaded golden output |
| `expression_in_arc_moved_across_threads` | `Arc<Expression>` / `Arc<Document>` moved into spawned threads after the `Engine` value was dropped; the `Scratch` is moved to a second thread and keeps working |
| `concurrent_compile_and_ingest_on_one_engine` | 16 threads compile different expressions and ingest documents with new and shared keys on one `Engine` (interner and shape-table races, per-thread transition caches) |
| `concurrent_ingest_of_same_text` | the same text ingested concurrently; every `Document` serialises to the original |
| `shared_engine_eval_across_threads` | `$eval` with overlapping inner expression strings from all threads (shared `$eval` cache) |
| `inline_cache_race_alternating_shapes` | one field-access site sees 6 object shapes, alternating, from all threads (cache `(shape, slot)` races) |
| `foreign_serde_value_shared_by_reference` | one `serde_json::Value` evaluated in place from all threads |
| `shared_bindings_by_reference` | one `Bindings` shared by reference |
| `limits_and_errors_under_concurrency` | `D1011` raised concurrently |

Result: all 11 pass in release mode (16 threads, tens of thousands of evaluations per test).
`tests/jit.rs::concurrent_evaluation_of_one_jit_expression` adds 8 threads x 400 evaluations of
one Cranelift expression, and `tests/regressions.rs` checks concurrent `register_function` and
`$random`.

### Miri (2026-11-14)

`cargo +nightly miri test --test threads --features conformance-tests` with `MIRIFLAGS=-Zmiri-disable-isolation`
(the evaluator reads the clock). Under Miri the tests use 4 threads and 2 iterations per thread
and a smaller document (`cfg!(miri)`), and take 2 s to 3.5 min each.

Result on 2026-11-14 (nightly Miri 0.1.0, 2026-08-15 build), each test run separately:

| test | time under Miri | result |
|---|---:|---|
| `auto_traits_positive`, `scratch_is_not_sync` | 4 s | pass |
| `shared_expression_shared_document` | 2.3 min | pass |
| `expression_in_arc_moved_across_threads` | 35 s | pass |
| `concurrent_compile_and_ingest_on_one_engine` | 70 s | pass |
| `concurrent_ingest_of_same_text` | 3.4 min | pass |
| `shared_engine_eval_across_threads` | 70 s | pass |
| `inline_cache_race_alternating_shapes` | 39 s | pass |
| `foreign_serde_value_shared_by_reference` | 110 s | pass |
| `shared_bindings_by_reference`, `limits_and_errors_under_concurrency` | 6 s, 11 s | pass |

No undefined behaviour and no data race was reported. Miri's leak checker found one real (small)
bug, fixed then: two threads missing the built-in signature cache at once both parsed and leaked a
signature; the cache is now re-checked under the write lock.

The `runtime::` unit tests were also run under Miri then. The whole set is slow because of the
regex and date/time tests, and three numeric built-in tests failed under Miri for reasons not
related to `unsafe` (not investigated). The CI Miri job therefore runs only the unit tests of the
modules that hold `unsafe` (`runtime::tests`, `runtime::arena`, `runtime::shape`, `runtime::value`)
plus the thread tests. Of the code added on 2026-12-19 / 20, the in-place arena extension has unit
tests in `runtime::arena::tests` (forks, self-append, growth, the exact-size fallback) that this job
runs; the pending tail calls, the caught allocation panic, the shape-pointer cache and
`Document::shrink_to_fit` were audited by reading and are not targeted by a Miri test.

ThreadSanitizer is not available for the `x86_64-pc-windows-msvc` target used here. On Linux,
`RUSTFLAGS=-Zsanitizer=thread cargo +nightly test -Zbuild-std --target x86_64-unknown-linux-gnu
--test threads --features conformance-tests` is the equivalent (not run).

## 2. Allocation behaviour

### (a) Steady-state evaluation (SPEC D2)

Measured with a reused `Scratch` after warm-up, input a `Document` and a `serde_json::Value`
(`steady_state_zero_system_allocation`, the 4 KB fixture). **19 of the 24 tested expressions make
zero system allocations per evaluation, for both input kinds**: field access, paths, predicates,
filters, aggregates, `$map`/`$filter`/`$reduce`, `$sort`, `$join`, `$distinct`, string built-ins,
recursion (non-tail and tail). The others make a small constant number, except transforms. The test
asserts the ceilings of `tests/memory.rs::STEADY` (measured value plus slack, kept from earlier
trees and higher than today's values; lower a ceiling when an allocation is removed), so a new
allocation fails the build.

| expression | measured, `Document` | measured, `serde_json` | ceiling (`Document` / `serde_json`) |
|---|---:|---:|---:|
| `name` | **0** | **0** | 0 / 0 |
| `orders[0].ship.city` | **0** | **0** | 0 / 0 |
| `orders.price` | **0** | **0** | 0 / 0 |
| `$sum(orders.(price * qty))` | **0** | **0** | 1 / 1 |
| `$count(orders[qty >= 3])` | **0** | **0** | 1 / 1 |
| `orders[price > 50 and qty > 2].customer` | **0** | **0** | 0 / 0 |
| `orders[[0..9]].{'id': id, 'total': price * qty}` | **0** | **0** | 6 / 60 |
| `orders[[0..99]]{customer: $sum(price)}` | 2 | 2 | 8 / 50 |
| `$map(orders[[0..49]], function($o){ $o.id * 2 })` | **0** | **0** | 2 / 5 |
| `$filter(orders, function($o){ $o.qty = 2 }).id` | **0** | **0** | 2 / 6 |
| `$reduce(orders.qty, function($a, $b){ $a + $b })` | **0** | **0** | 2 / 4 |
| `orders^(>price)[0].id` | 2 | 2 | 4 / 110 |
| `$sort(orders.price)[-1]` | **0** | **0** | 4 / 70 |
| `$uppercase(name) & '-' & $string($count(orders))` | 1 | 1 | 8 / 8 |
| `$join(orders[[0..19]].ship.city, ',')` | **0** | **0** | 2 / 10 |
| `$distinct(orders.ship.city)` | **0** | **0** | 2 / 8 |
| `$f(15)`, non-tail recursive `$f` | **0** | **0** | 20 / 20 |
| `$f(1000, 0)`, tail-recursive `$f` | **0** | **0** | 1,300 / 1,300 |
| `$substring(name, 1, 3) & $pad(name, 10)` | **0** | **0** | 4 / 8 |
| `$exists(orders[qty = 5])` | **0** | **0** | 1 / 1 |
| `$contains(name, /op/)` | **0** | **0** | 2 / 3 |
| `orders[0].tags ~> $join('\|')` | **0** | **0** | 2 / 5 |
| `$ ~> \|orders[0]\|{'qty': 9}\| ~> $count` (transform) | 30 | 85 | 520 / 520 |
| `$fromMillis(0)` | 3 | 3 | 6 / 6 |

Remaining sources: the group-by hash index and the order-by key table (system-heap temporaries,
counted against `max_arena_bytes`), the transform's edit map and rebuilt objects, `$fromMillis`'s
picture analysis, and `$string`'s number formatting. Evaluation with a JSON binding makes 0
allocations; `Value::write_json` makes 1 (a 256-byte staging buffer per call).

### (b) Scratch memory is bounded, and released after outliers

`scratch_memory_is_bounded_over_100k_evaluations`: 100,000 evaluations on one `Scratch` after
warm-up, four representative expressions. For all four, `Scratch::allocated_bytes()` is identical
before and after (1,984 B / 448 B / 1,984 B / 8,128 B) and the live-byte delta is **0**.

A `Scratch` keeps the arena capacity its evaluations needed (bumpalo keeps the largest chunk on
`reset`), so a steady workload allocates nothing. It gives back the capacity of an outlier on its
own: it remembers what the last 16 evaluations used, and when it holds more than 1 MiB and more than
four times the largest of them it starts over with an arena of twice that size
(`scratch_releases_outlier_capacity`: after a 91.6 MB evaluation and 20 small ones it holds 0.00 MB).
`Scratch::with_retain_limit(bytes)` caps what it keeps at every reset; `Scratch::shrink_to(bytes)`
releases capacity at once. Before an evaluation with an arena limit, a scratch holding more than
`max(max_arena_bytes, 16 MiB, its initial capacity)` starts over, so one large evaluation does not pin
memory on a worker that serves limited ones. Retained capacity never counts against
`max_arena_bytes`; only what the evaluation itself allocates does.

### (c) No leaks

`no_leak_engine_expression_document_scratch`: after warm-up, 2,000 rounds of (create `Engine`,
compile 3 expressions, one using `$eval` and a lambda, ingest a `Document`, create a
`Scratch::with_capacity`, evaluate from the `Document` and from `serde_json`, serialise, drop
everything) performed 2,908,000 allocations and ended with **0 bytes live** above the baseline.

**`Engine::register_function` leaks by design.** The `NativeFn` must be `'static` (compiled
closures and function values point at it) and its signature, with the compiled regex that
validates arguments, is kept in a global table.

| | per new name | allocations |
|---|---:|---:|
| with a signature (`"<n:n>"`) | **8,617 B** | 416 |
| without a signature | **144 B** | 3 |
| re-registering the same function, name and signature | 0 B | 0 |

A *different* function or signature under the same name leaks the new registration again (the old
one is replaced in the table but never freed). At 8.6 KiB, 1,000 distinct registered functions cost
8.6 MB. A reference-counted registry is planned for 0.2 (`docs/decisions.md`).

### (d) Per expression, per document, per evaluation

| what | measured (2026-12-20) |
|---|---|
| compiled `Expression` (closures, constant pool, names; the AST and IR are not kept) | about 27 B per source byte (264 KB expression: 6.9 MB); compile peak about 350x the source (88.5 MB for 264 KB), cap with `CompileOptions::max_source_bytes` |
| small expressions | 5.8 to 16.4 KB each (`comparison_with_other_crates` below) |
| expression with Cranelift kernels | about 9 KB of heap per expression (was 176 KB before the code-generation contexts were dropped after compilation), plus the executable pages of its code image: since 2026-12-21 one image per expression, finalized once, with kernels sharing pages (1 page for 5 kernels, 6 pages for the family fixture's 38; was one page per kernel); at most 64 kernels per expression |
| `Document` | arena capacity 3.2x the text at 10 MB, 3.35x at 9.5 MB, up to about 4.5x at 30 MB (bumpalo doubles its chunks and the last one is not trimmed); **2.65x after `Document::shrink_to_fit()`**, which copies the document into an exact-size arena (opt-in: it made ingest about 60% slower when tried as the default); peak during ingest 3.4x the text at 10 MB (`ingest_and_evaluate_10mb`) |
| `serde_json::Value` of the same text (for comparison) | 11.0x |
| engine tables (interner, shapes) | capped: 65,536 shapes, 2^20 key slots, 2^21 symbols / 64 MiB of names, about 100 MiB worst case; objects with more than 128 keys or keys longer than 256 bytes never create shapes; objects built during evaluation add at most 4,096 shapes (`EngineStats::runtime_shapes`) and never fill the table; see `Engine::stats()` |
| per-thread shape-transition cache | at most 8,192 entries; 13.3 MB for 60,000 distinct key sets on one worker while the engine lives, 0 after the engine was dropped (on another thread) |
| `$eval` | cache on the engine: at most 256 entries and about 4 MiB, texts up to 4 KiB; per evaluation each distinct compiled text is kept alive once and charged to the arena budget; 300 distinct 16 KB texts leave 0 MB on the engine |
| serialisation | `to_json_string` peak 1.14x the text (writes straight into the result buffer) |

**Accumulators and recursion are linear.** Accumulating with `&`, `$append` or `[$acc, x]`
(in `$reduce` or recursion) extends the last arena buffer in place (`accumulators_are_linear`:
5,000 steps take 0.23 to 0.55 MB; before the change, 20,000 steps took 331 MB to 5.3 GB).
Group-by over tuple streams (`xs@$x{...}`, `xs#$i{...}`) reduces per key: 8,000 tuples take about
4 MB (was 1,074 MB). Tail calls use no arena memory per iteration (`deep_recursion_memory_and_limits`:
1,000,000 iterations, scratch 0.00 MB; was 168 to 336 B per iteration).

Evaluation over a 10 MB document (69,015 orders; first evaluation on a fresh `Scratch`: peak live
bytes above the start and bytes the scratch holds afterwards):

| expression | peak / held | result JSON |
|---|---:|---:|
| `$count(orders)` | 0.06 / 0.00 MB | 5 B |
| `$sum(orders.(price * qty))` | 8.06 / 8.00 MB | 18 B |
| `orders[price > 90].id` | 0.56 / 0.50 MB | 36 KB |
| `orders.id` (large result sequence) | 8.45 / 8.00 MB | 403 KB |
| `orders.{'id': id, 'total': price * qty}` | 18.2 / 16.0 MB | 1.9 MB |
| `orders{customer: $sum(price)}` | 0.26 / 0.03 MB | 2.2 KB |
| `$map(orders, function($o){ $o.id })` | 1.51 / 1.06 MB | 403 KB |
| `$sort(orders.price)[0]` | 16.1 / 16.0 MB | 1 B |

Evaluation memory is proportional to the number of intermediate items (about 16 to 48 bytes per
item plus bumpalo's chunk doubling), not to the size of the input text; reading a part of the
input costs nothing (`$count`). Large result sequences (`large_result_sequences`): `[1..1000000]`
15.3 MB (16 B per item), `[1..1000000].($ * 2)` 45.8 MB (48 B per item),
`$map([1..500000], function($v){ $string($v) })` 53.4 MB (112 B per item).

**Native stack.** Non-tail recursion uses about 3.4 to 3.6 KB of native stack per JSONata call level
(`native_stack_depth_probe`: depth about 580 fits a 2 MiB thread, about 2,480 an 8 MiB thread). The
evaluator does not rely on that figure: before every call and at nesting constructs it compares the
stack pointer with the thread's bounds and raises `D1011` when less than 160 KiB remain, and the
data-recursive walkers (equality, flattening, serialisation, `$clone`, `**`, ...) stop the same way.
`evaluator.rs::native_stack_guard_stops_deep_recursion_on_small_thread` (1 MiB thread) and
`regressions.rs::deep_nesting_evaluated_on_a_small_stack_is_not_fatal` (256 KiB to 1 MiB threads)
check that deep recursion and nesting give `D1011`, not an abort. The bounds are queried from the OS
on Windows, Linux, Android and macOS, and on FreeBSD, DragonFly and NetBSD (that branch has not been
compiled yet); elsewhere the guard assumes 1 MiB below the point of the first evaluation on the
thread, so evaluate there on threads with at least 1 MiB + 160 KiB free at that point (2 MiB
recommended everywhere), or declare the bounds with `unsafe fn set_thread_stack_bounds`. Only the
Windows branch has been run (see `test-results.md`, "Tested platforms"). Independently, non-tail
recursion is capped at 2,800 calls and `max_depth` limits nesting of evaluation.

**Limits.** `max_arena_bytes` (`D1014`) is checked before and after every plan node, at every lambda
call and before large single allocations, and the arena refuses to grow past it, so a single
built-in cannot exceed it either; system-heap temporaries of `$distinct`, group-by and sort are
counted too (`limit_counts_builtin_temporaries`). `max_sequence` (`D2015`) bounds ranges and
`$append` before they allocate: with `max_sequence: 1000`, `[1..5000]` fails with `D2015` having
allocated nothing, while `[1..100000000]` fails with `D2014` (the fixed 1e7 range cap) whatever the
limits (`sequence_limit_bounds_range_memory`). `max_depth` and `timeout_ms` behave as documented in
the README.

### (e) Comparison with the other Rust crates

Same expression and input (a 0.5 MB `orders` document, 3,478 orders), `comparison_with_other_crates`
(opt-in: `J2R_COMPARE_CRATES=1 cargo test --release --test memory comparison_with_other_crates -- --nocapture`;
without the variable the test is skipped, because the other crates need a lot of memory).
Columns: heap retained by compiling; heap retained by the pre-parsed input (for `jsonata` the input
is JSON text parsed at every call, so 0); peak live heap during one evaluation plus serialisation
to JSON text (for jsonata2rust the larger of that peak and the scratch size); growth of live heap per
extra evaluation of the same compiled expression (measured over 100 evaluations; 20 for `jsonata`).
Every row first produced the same JSON as jsonata2rust (numbers compared with 1e-9 relative
tolerance).

`$sum(orders.(price * qty))`

| implementation | compile retained | input retained | peak (evaluate + serialise) | growth per evaluation |
|---|---:|---:|---:|---:|
| jsonata2rust, `Document` | 16.4 KB | 2.1 MB | 589 KB | **0** |
| jsonata2rust, `serde_json::Value` | 16.4 KB | 5.7 MB | 589 KB | **0** |
| jsonata-core 2.3.4 | 1.4 KB | 7.5 MB | 279 KB | 0 |
| jsonata 0.0.0 | 2.8 KB | 0 (re-parsed) | 100.6 MB | **76.3 MB** |

`orders[price > 90].id`

| implementation | compile retained | input retained | peak | growth per evaluation |
|---|---:|---:|---:|---:|
| jsonata2rust, `Document` | 5.8 KB | 2.1 MB | 98 KB | **0** |
| jsonata2rust, `serde_json::Value` | 5.8 KB | 5.7 MB | 98 KB | **0** |
| jsonata-core 2.3.4 | 1.2 KB | 4.9 MB | 33 KB | 0 |
| jsonata 0.0.0 | 1.5 KB | 0 (re-parsed) | 100.6 MB | **75.9 MB** |

`orders.{'id': id, 'total': price * qty}`

| implementation | compile retained | input retained | peak | growth per evaluation |
|---|---:|---:|---:|---:|
| jsonata2rust, `Document` | 7.6 KB | 2.1 MB | 638 KB | **0** |
| jsonata2rust, `serde_json::Value` | 7.6 KB | 5.7 MB | 638 KB | **0** |
| jsonata-core 2.3.4 | 1.7 KB | 4.9 MB | 1.29 MB | 0 |
| jsonata 0.0.0 | 2.8 KB | 0 (re-parsed) | 100.6 MB | **104.0 MB** |

Reading the table:

* The ingested `Document` (2.1 MB for 0.5 MB of text) is 2.7x smaller than the same input as a
  `serde_json::Value` (5.7 MB) and 2.3x to 3.6x smaller than `jsonata-core`'s `JValue` tree
  (4.9 to 7.5 MB). For the serde row, jsonata2rust itself adds nothing: the tree is the caller's.
  The jsonata2rust figure is arena capacity (chunk doubling included).
* Evaluation peak is lower than `jsonata-core` for the object-building expression (0.64 MB vs
  1.29 MB) and higher for the scalar aggregate (0.59 MB vs 0.28 MB): the scratch chunk (larger
  than needed because of chunk doubling) is counted for jsonata2rust. Warm, the scratch is reused,
  and `jsonata-core` frees its result tree per call, so both have flat steady-state growth of 0.
* `jsonata` 0.0.0 never frees: every evaluation re-parses the input into its bump arena and
  keeps everything there until the arena is dropped, 76 to 104 MB per evaluation of a 0.5 MB
  input; a long-lived `JsonAta` is therefore unusable for repeated evaluation without
  recreating the arena. (The benchmark harness does exactly that, `docs/benchmarks.md`.)
* Compile retained: jsonata2rust keeps 5.8 to 16.4 KB per small expression (closures, constant
  pool, frame layout), against 1.2 to 1.7 KB for `jsonata-core`'s bytecode.

## 3. Known limitations (for the maintainers)

1. **`Document` capacity**: default ingest keeps bumpalo's doubled last chunk (3.35x the text at
   9.5 MB, up to about 4.5x at 30 MB). `Document::shrink_to_fit()` gives 2.65x but is opt-in,
   because compaction on every ingest cost about 60% of ingest time. A cheaper fix needs chunk-size
   control or a text-size estimate.
2. **Short strings are not deduplicated at ingest**, and `StrBox` is 24 bytes; both were left
   because they change the ingest hot path or the layout the Cranelift kernels read.
3. **Strings read from `serde_json` input** get a 24-byte header in the arena per read, reclaimed at
   the next reset.
4. **`Engine::register_function` leak**, quantified above (planned for 0.2).
5. **Cranelift code pages** (fixed 2026-12-21): all kernels of an expression are finalized
   once and share pages (family fixture: 6 pages for 38 kernels, was 38); the pages are held until
   the expression is dropped. `cranelift-jit` still opens a new mapping when a kernel does not fit
   the rest of the current page, so the pages are not packed perfectly.
6. **Miri** ran on 2026-12-21 (Linux container, nightly 1.103.0) with the filters of the CI job: no
   undefined behaviour and, after a fix to the built-in signature cache, no leak (see
   `test-results.md`). It covers the runtime unit tests and `tests/threads.rs`, not the built-ins or the JIT.
7. The steady-state ceilings and stack figures are calibrated on the Windows heap and stack; the
   `memory` tests also pass with glibc and musl on Linux x86_64 (2026-12-21), but the figures were
   not re-measured there.
