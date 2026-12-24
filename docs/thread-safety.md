# Thread safety: contract, requirements and test matrix

This page states what the crate guarantees when it is used from several threads, lists every lock
and every piece of process-wide or per-thread state, turns the guarantees into numbered, testable
requirements, and maps each requirement to the tests that check it (`tests/concurrency.rs`, plus
the older stress tests in `tests/threads.rs`). Results of the runs are in
[test-results.md](test-results.md); allocation figures are in
[memory-and-threads.md](memory-and-threads.md).

## 1. Contract

### 1.1 Types

| type | `Send` | `Sync` | how to share | what the type system prevents |
|---|---|---|---|---|
| `Engine` | yes | yes | clone it (an `Arc`) or pass `&Engine`; every method takes `&self` | nothing to prevent: every method may run on any number of threads at once |
| `Expression` | yes | yes | `&Expression` or `Arc<Expression>`; immutable after `compile` | nothing to prevent: `evaluate*` takes `&self` |
| `Document` | yes | yes | `&Document` or `Arc<Document>`; immutable after ingest | `shrink_to_fit` takes `&mut self`, so it cannot run while the document is shared |
| `Bindings` | yes | yes | `&Bindings` while evaluating; `set*` take `&mut self` | changing bindings while an evaluation reads them (borrow checker) |
| `Scratch` | yes | **no** | one per thread; move it (a worker pool may hand it from thread to thread) | sharing `&Scratch` between threads (`Scratch: !Sync`); two evaluations on one `Scratch` at once (`evaluate*` takes `&mut Scratch`) |
| `Arena` (`Scratch::arena`) | yes | **no** | never shared | sharing `&Arena` between threads |
| `Value<'a>` (a result) | yes | yes | `&Value` may be read (serialised, converted) by several scoped threads while the `Scratch` stays borrowed | using it after the next `evaluate*` on its `Scratch`, or moving the `Scratch` away while it is alive (borrow checker: it borrows the `Scratch`, the input and the `Expression`; the expression borrow is shared, so other evaluations of the same expression on other scratches are not affected) |
| `Ctx<'a>` (inside a native) | **no** | **no** | only the native function it was passed to, on that thread | moving it, or the `&mut Ctx`, to another thread; so a function value can never be called from another thread |
| `JsonataError`, `EngineStats`, `Limits`, `CompileOptions`, `NativeFn`, `Symbol`, `JsonOptions` | yes | yes | plain data | |

The `unsafe impl`s behind these rows, each with its argument in the source:

* `Document: Sync` (`runtime/document.rs`): the bump arena is only written by `parse` and by
  `shrink_to_fit(&mut self)`; shared access only reads immutable values.
* `Pool: Sync` (`compile/mod.rs`): the constant pool of an expression is written only while it
  compiles, on the compiling thread, before the `Expression` exists.
* `Jit: Send + Sync` (`jit/mod.rs`): the Cranelift module is touched only under its mutex while
  the expression compiles; afterwards the code is immutable and entry points are atomics.
* `Closure`, `EvalBinding`, `ObjFast: Send + Sync` (`compile/call.rs`, `compile/eval.rs`,
  `compile/fastpath.rs`): run-time records that live in one evaluation's arena and are only
  touched by that evaluation. This holds because `Scratch: !Sync`, `evaluate*` takes
  `&mut Scratch`, and `Ctx: !Send`, so a function value cannot be called outside the evaluation
  (and thread) that created it. The process-wide `PENDING_CL` record is never written.
* `ShapePtr: Send + Sync` (`runtime/shape.rs`): shapes are immutable once created and freed only
  when the engine storage is dropped.
* `Arena: Send` (`runtime/arena.rs`): moving the whole arena (inside a `Scratch`) is fine; it is
  `!Sync`.

Compile-fail doc tests on [`Scratch`](../src/api.rs) and [`Ctx`](../src/runtime/ctx.rs) show the
rejected programs: a `&Scratch` captured by a spawned thread, the same `Scratch` used by two
threads at once, a result kept while its `Scratch` moves to another thread, a `&Arena` sent to
another thread, and a native that moves its `Ctx` to another thread.

### 1.2 Behaviour

* **Concurrent use is unrestricted.** Any number of threads may at once compile, ingest,
  evaluate (the same or different expressions, the same or different documents and bindings),
  call `register_function`, `intern`, `stats` and `explain` on one `Engine`, each thread with its
  own `Scratch`.
* **Results do not depend on concurrency.** An evaluation returns the same JSON (or the same error
  code) as the same evaluation run alone, whatever runs on other threads at the same time. The
  exceptions are only the documented non-deterministic built-ins (`$now`, `$millis`, `$random`,
  `$shuffle`) and the order of the shapes and symbols created in the engine's tables (not
  observable in results).
* **Nothing leaks between evaluations.** Bindings, variables, `$now`/`$millis` (captured once per
  evaluation), the `$random`/`$shuffle` stream (per evaluation), limit state (start time, depth,
  arena budget, the walk-time budget and the stack-trip record) belong to one evaluation on one
  thread. An evaluation that fails a limit, returns an error or panics in a registered native has
  no effect on any other evaluation, on this thread or another.
* **Non-blocking.** No lock of this crate is held while a registered native function runs, while
  `$eval`'d code runs, while a regex callback runs, or during any evaluation step: an evaluation
  that is blocked or runs for a long time (inside a native, in a loop stopped only by a timeout)
  never delays another thread's compile, ingest, evaluation (of the same `Expression` too),
  `$eval`, regex built-ins or `register_function`. Locks are held only for bounded table work
  (section 1.3). A native may re-enter the engine (compile, ingest, evaluate another expression
  or the same one with another `Scratch`, register a function) without deadlock.
* **Lifetimes.** `Document`s and `Expression`s keep the engine storage alive; the `Engine` value
  they came from may be dropped on any thread at any time, as may other expressions and engines,
  while evaluations run. An `Expression`'s native code (Cranelift) is freed only with the
  `Expression` itself.
* **Panics.** A panic in a registered native unwinds out of the `evaluate*` call on that thread
  only (the crate catches it to restore its per-thread state, then resumes it). The `Scratch`
  stays usable; every internal lock is poison-tolerant, so other threads are not affected.
* **Bounded memory.** Concurrent use does not add unbounded growth: per-thread caches are
  bounded (section 1.4) and released when the thread exits; the engine tables keep their caps.

Not guaranteed: fairness or a particular speed-up. Shared work is internally serialised for a
few microseconds at a time (an engine's interner or shape table while new keys or shapes are
created, the `$eval` cache lookup, the process-wide signature table on dynamic native calls), so
workloads that create new keys on every evaluation scale less than steady-state ones.

### 1.3 Locks

Every lock in the crate (all are `std::sync`; all are poison-tolerant:
`lock().unwrap_or_else(|e| e.into_inner())`, because every critical section leaves the data
valid). None is held across user code, across `$eval`'d code, or across an evaluation step.

| # | lock | scope | protects | taken by | held for | never held across |
|---|---|---|---|---|---|---|
| L1 | `Interner::inner` (`RwLock`, `runtime/shape.rs`) | engine | key -> symbol map, names, byte count | compile (field names), ingest and run-time object construction on a transition-cache miss, `Engine::intern`, `stats` | a hash lookup (read); lookup + one `Arc<str>` allocation + insert (write) | anything else: released before the shape table is locked |
| L2 | `ShapeTable::inner` (`Mutex`, `runtime/shape.rs`) | engine | shape list, transition map, slot and run-time counters | a miss of the per-thread transition cache (first time a thread sees a key after a given shape), `stats` | one lookup, and on a new shape one allocation of O(keys) | ingest of the rest of the document, evaluation |
| L3 | `EngineExt::natives` (`RwLock`, `compile/mod.rs`) | engine | registered natives by name | name resolution while compiling (also `$eval` compile, `explain`) (read); `register_function` (write) | one map lookup (read); a signature parse, two leaked allocations, L5 and one insert (write) | the call of any native |
| L4 | `EngineExt::eval_cache` (`Mutex`, `compile/mod.rs`) | engine | the `$eval` cache (256 entries, 4 MiB, LRU) | every `$eval` call with a text of at most 4 KiB: once to look up, once to insert after a miss | a hash lookup plus an `Arc` clone; on insert the eviction of the least recently used entries | the parse, compile and run of the `$eval` text (all done without it) |
| L5 | `NATIVE_SIGS` (`RwLock`, `compile/call.rs`) | process | signature of each native by address | calls of function *values* that are natives (`$f := $uppercase; $f(x)`, bound natives, natives as callbacks) and signature lookups while compiling (read); `register_function` and the first call of an unregistered native (write) | one lookup (read); one parse + insert (write) | the native call itself (the guard is dropped before) |
| L6 | `LIVE` (`Mutex`, `runtime/shape.rs`) | process | ids of the live engines | `Engine::new`, the drop of an engine's storage, and the first transition-cache insert on a thread after some engine was dropped | a push, a `retain` over the live ids | anything else |
| L7 | `Pool::regexes` (`Mutex`, `compile/mod.rs`) | expression | compiled regex literals of the expression | compile only (the expression is not shared yet) | a push | evaluation (never taken there) |
| L8 | `Jit::inner`, `Jit::sites`, `Jit::disabled` (`Mutex`, `jit/mod.rs`, feature `cranelift`) | expression | Cranelift module and contexts, list of sites, disabled reason | compile (`define`, `finish`), `explain` | code generation of one kernel; finalisation | evaluation: kernels are called through atomic entry points without a lock |
| L9 | `OnceLock`s: built-in table, URL wrappers, `NATIVE_SIGS` init, host ISA (`cranelift`), empty `Bindings`, two picture regexes, the number-words table | process | one-time initialisation | first use | the initialiser (no user code; at most a layout probe and a few regex compiles) | anything after initialisation (reads are lock-free) |

Locks outside the crate: the global allocator (whatever the system allocator does), the
`regex` crate's per-regex pool of matching caches (a thread takes a cache for one search and
returns it; a thread that holds one, for example while a `$replace` callback runs, makes others
use another cache, it never blocks them), the standard library's panic hook and `stderr` (only
while a panic message is printed).

Lock order: L3 -> L5 (`register_function`); L1 is released before L2 is taken; L6 is taken
while the thread's own transition cache is borrowed (a thread-local, not a lock). No other lock is
taken while one is held, so no cycle exists.

### 1.4 Atomics, per-thread state and process-wide state without locks

| state | kind | notes |
|---|---|---|
| inline caches of field reads (`FieldCache`) | `AtomicU64` per compiled site | packed `(shape id, slot)`; races are benign (a stale entry is a miss and the slot is bounds-checked); Cranelift kernels read the word with a plain aligned 64-bit load and update it through `field_slow` |
| `StrBox::ascii` | `AtomicU8` per string | lazily computed is-ASCII flag of strings that point into caller-owned text (`serde_json` input) |
| `ShapeTable::full`, `runtime_full` | `AtomicBool` per engine | set once the caps are reached |
| `natives_gen` | `AtomicU64` per engine | bumped by `register_function` (release) after the new native is inserted, read by `$eval` (acquire) before it resolves names; part of the `$eval` cache key |
| engine ids, scope ids, `DROPPED` epoch | `AtomicU64` per process | ids are never reused, so per-thread caches keyed by engine id never see a reused id |
| kernel entry points (`Entry`) | `AtomicPtr` per kernel | published with release after the code is executable, read with acquire |
| shape-transition cache (`TCACHE`) | thread-local | per thread, the last 4 engines, at most 8,192 entries each; entries of dropped engines are purged at the next miss |
| stack bounds, stack-trip record | thread-local | `runtime/stack.rs`; the record is taken before and restored after every evaluation (also nested ones and on panic) |
| walk-time budget | thread-local | `runtime/budget.rs`; installed only for evaluations with a timeout, the enclosing budget is restored after the evaluation (also on panic) |
| `$toMillis` picture plans | thread-local | 8 per thread, pictures of at most 256 bytes |
| `$now`/`$millis` clock, `$random` stream, depth, arena budget, pending tail call | per evaluation (`Ctx`) | never shared |

## 2. Requirements

Each requirement is checked by the cases in section 4 (column "requirement").

* **TS-1 Types.** `Engine`, `Expression`, `Document`, `Bindings`, `Value<'_>`, `JsonataError`,
  `EngineStats`, `Limits`, `CompileOptions`, `NativeFn`, `Symbol`, `JsonOptions` are
  `Send + Sync`; `Scratch` and `Arena` are `Send`; `Scratch`, `Arena` and `Ctx` are not `Sync`;
  `Ctx` is not `Send`. The misuse programs of section 1.1 do not compile.
* **TS-2 Concurrent compile.** Compiling different sources, and the same sources, on one engine
  from many threads at once gives expressions that evaluate exactly like expressions compiled
  alone; `explain()` is the same; compile errors (code and position) are the same; compiling the
  same sources concurrently creates no more symbols or shapes than compiling them once.
* **TS-3 Compile while evaluating.** Compiling (including compiles that intern new keys) while
  other threads evaluate leaves the results of the evaluations unchanged.
* **TS-4 Different expressions.** Many threads evaluating different expressions of one engine on
  one shared document, or on their own documents, get the single-threaded results.
* **TS-5 Same expression.** One `Expression` evaluated from many threads at once, each with its
  own `Scratch`, gives the single-threaded result: on one shared `Document`, on different
  documents per thread (different shapes), with different `Bindings` per thread, with one shared
  `Bindings`, through every `evaluate*` entry point, with the `Scratch` moved between threads.
* **TS-6 Shared input.** One `Document`, and one foreign `serde_json::Value`, may be read by many
  threads and expressions at once; a result `Value` may be read by several threads at once.
* **TS-7 Determinism over a corpus.** Every expression x input pair of the differential corpus
  (`tests/corpus/differential.rs`, used by `tests/differential.rs` too) gives, under 8 threads in
  different orders, the result it gives alone; with the specialised compiler and with the
  generic reference compiler; for `Document` and `serde_json` input.
* **TS-8 `$eval`.** `$eval` under concurrency (cache hits, misses, LRU eviction by other threads,
  nesting, the cache invalidation by `register_function`) gives the single-threaded results, and
  `$eval` code only sees the bindings and variables of its own evaluation.
* **TS-9 Regex built-ins.** `$match`, `$replace` (with string and function replacements),
  `$split` and `$contains` with linear-time and backtracking patterns give the single-threaded
  results under concurrency.
* **TS-10 Date/time.** `$toMillis`/`$fromMillis` with pictures and time zones, with more pictures
  than the per-thread cache holds, give the single-threaded results under concurrency.
* **TS-11 Clock.** `$now()`/`$millis()` return one value per evaluation (every call in one
  evaluation agrees), taken during that evaluation (between the wall-clock times before and
  after the call), never a value captured by another evaluation or thread.
* **TS-12 Random.** `$random()` values are in `[0, 1)`, do not repeat within an evaluation, and
  the streams of concurrent evaluations differ; `$shuffle` returns a permutation.
* **TS-13 No leakage of variables.** A binding or variable of one evaluation is never visible to
  another evaluation, on the same thread or another, also through `$eval`.
* **TS-14 Limits are per evaluation.** A timeout, depth, arena or stack failure of one
  evaluation does not change the result of any other evaluation running at the same time (same
  or different expression, limited or not); limits of one `Expression` are measured per
  evaluation (its clock starts at each call); the stack guard uses the bounds of the evaluating
  thread.
* **TS-15 Per-thread state is restored.** After an evaluation that failed a limit, tripped the
  stack guard or panicked in a native, the next evaluation on that thread (with or without
  limits) is not cut short and gives its normal result.
* **TS-16 Error isolation.** An error or a panic of a registered native on one thread affects only
  that evaluation: other threads' evaluations, later evaluations with the same `Scratch`, and
  `compile`, `register_function`, `$eval` and regex built-ins on every thread keep working.
* **TS-17 Engine isolation.** Engines are independent: registered natives, tables and statistics
  of one engine are not affected by another used at the same time; a document of one engine used
  with an expression of another fails with `D1040` and changes nothing; one thread may use more
  engines than its transition cache holds.
* **TS-18 Drop.** An `Expression`, an `Engine` handle, a `Document`, or a whole engine (all its
  handles) may be dropped on one thread while other threads evaluate other expressions or the
  same expression (held through an `Arc`); the last `Arc` may be dropped on any thread.
* **TS-19 Shape table under concurrent ingest.** Concurrent ingest of documents with many
  different and overlapping key sets gives documents that serialise back to their input and are
  read correctly by expressions compiled before; the number of shapes and symbols equals the
  number single-threaded ingest creates; at the caps (shapes, run-time shapes) the results stay
  correct (dictionary mode) and the counts stay within the caps.
* **TS-20 Memory.** Many concurrent iterations after a warm-up, and many short-lived threads, do
  not grow the live heap beyond a small constant.
* **TS-21 JIT (feature `cranelift`).** Expressions with Cranelift kernels give the closure path's
  results when shared by many threads, with some threads deopting (foreign input, mixed types,
  dictionary objects) and others not; JIT expressions may be compiled concurrently and dropped
  while other JIT expressions run.
* **TS-22 Re-entrance.** A registered native may compile, ingest, register functions and evaluate
  (another expression, or the same one with another `Scratch`) on the engine that is evaluating
  it, without deadlock and with correct results.

### 2.1 Non-blocking requirements

* **NB-1 Blocked native.** While thread A is blocked inside a registered native called by
  expression E1 (possibly from inside `$eval` code or a `$replace` callback), other threads
  complete, before A is released: compiling new expressions, evaluating E1 with another
  `Scratch`, evaluating other expressions, ingesting documents with new keys, `$eval` (same text
  and new texts), regex built-ins (the same regex literal as A), `register_function`, `intern`,
  `stats` and `explain`. Also with 7 of 8 threads blocked at once.
* **NB-2 Long evaluation, long compile.** While thread A runs an evaluation that only a `Limits`
  timeout stops, other threads complete the work of NB-1; while thread A compiles a very large
  expression, other threads compile and evaluate small ones.
* **NB-3 Drop while blocked.** Dropping an `Expression` (also a JIT one), an `Engine` handle, a
  `Document` or a whole other engine while thread A is blocked inside an evaluation of another
  expression neither waits for A nor disturbs it.
* **NB-4 Scaling (informational).** With `J2R_SCALING=1`, N threads evaluating the same
  expression, and N threads evaluating different expressions, run at least 1.3 times as fast as
  one thread when 4 or more cores are available; the factors are printed. Never run by default.

## 3. How the tests are built

* **Synchronisation.** Threads start together at a `Barrier`; a thread that must be inside a
  native is detected through a `Gate` (a `Mutex` + `Condvar` the native waits on after
  announcing itself); results travel through `mpsc` channels. Sleeps are never used to order
  events.
* **Failure detectors.** Waits that would hang on a deadlock use `recv_timeout` with a bound from
  `time_bound(secs)` (10x in debug builds, times `J2R_TEST_TIME_SCALE`), and each test body runs
  under a watchdog thread, so a deadlock fails one test with a message instead of hanging the
  run. A guard object opens every gate on drop, so a failing assertion never leaves a blocked
  thread behind.
* **Golden values.** Each result is compared with the result of the same evaluation run alone on
  the test thread before any concurrency (JSON text or error code).
* **Size.** At most 8 threads (4 under Miri); iteration counts are small enough for each test to
  finish in seconds in release builds, and shrink under Miri. The memory cases run in a child
  process (a re-exec of the test binary, filtered to the test) so the global allocation counters
  see only that test.
* **Features.** Cases marked `cranelift` are compiled only with that feature
  (`#[cfg(feature = "cranelift")]`); the others run in both builds. With `cranelift`, cases that
  compile expressions also compile them with the JIT where noted.

## 4. Test-case matrix

Test names are `<case id>_<description>` in `tests/concurrency.rs`. "Threads" counts worker
threads. Budgets are for a release build on a 4-core machine.

| case | requirement | scenario | threads | assertion | deterministic by | budget |
|---|---|---|---|---|---|---|
| ts01 | TS-1 | compile-time bounds `Send + Sync` / `Send` for every public type of the contract | 0 | it compiles | type system | - |
| ts02 | TS-1 | `Scratch`, `Arena`, `Ctx` are not `Sync`, `Ctx` is not `Send` (ambiguity trick); compile-fail doc tests on `Scratch` and `Ctx` | 0 | it compiles (the ambiguous calls would not); the doc tests fail to compile | type system | - |
| ts03 | TS-2 | 8 threads compile disjoint slices of the corpus on one engine, then evaluate them on all corpus inputs | 8 | every result equals the golden one; `explain()` equals the single-threaded one | barrier; golden from a separate single-threaded compile | 2 s |
| ts04 | TS-2 | 8 threads compile the same 40 sources at once, round after round (barrier per round) | 8 | all expressions behave identically; symbol and shape counts equal those of a fresh engine that compiled the sources once | barrier per round; exact counts | 1 s |
| ts05 | TS-2 | sources with syntax and static errors compiled concurrently with valid ones | 8 | error code and position equal the single-threaded ones; valid ones evaluate correctly | barrier; golden errors | 0.5 s |
| ts06 | TS-3 | 4 threads compile expressions with new field names and object constructors (interner and shape growth) while 4 threads evaluate fixed expressions on a shared document | 8 | the evaluators' results equal the golden ones in every round; the compiled expressions are correct | barrier; evaluators run a fixed number of rounds | 2 s |
| ts07 | TS-4 | each thread evaluates its own set of expressions on one shared document | 8 | golden results | barrier | 1 s |
| ts08 | TS-4 | each thread evaluates different expressions on its own documents (different shapes per thread) | 8 | golden results | barrier | 1 s |
| ts09 | TS-5 | one expression, one shared document, 8 threads | 8 | golden result in every iteration | barrier | 1 s |
| ts10 | TS-5 | one expression, documents of different shapes per thread (inline caches retargeted by every thread) | 8 | golden result per document | barrier; per-thread rotation | 1 s |
| ts11 | TS-5, TS-13 | one expression, own `Bindings` per thread (values and a bound native), threads re-create their bindings every round | 8 | each thread sees exactly its own values | barrier; values derived from the thread number | 1 s |
| ts12 | TS-5 | one expression, one shared `Bindings` by reference, different documents per thread | 8 | golden results | barrier | 0.5 s |
| ts13 | TS-5 | `evaluate`, `evaluate_with`, `evaluate_with_opt`, `evaluate_serde`, `evaluate_serde_with_opt`, `evaluate_to_writer`, `evaluate_json` of one expression mixed across threads | 8 | the same JSON from every entry point | barrier | 1 s |
| ts14 | TS-5 | `Scratch`es handed round a ring of threads through channels (worker-pool pattern), each hop evaluates | 8 | golden results; every scratch made the full round | channels | 1 s |
| ts15 | TS-6 | one `Document` and one `Arc<Document>`: many expressions on many threads; the last `Arc` is dropped on a worker | 8 | golden results; the `Weak` no longer upgrades after the join | barrier; `Weak` | 1 s |
| ts16 | TS-6 | one foreign `serde_json::Value` read by 8 threads while 8 other threads ingest the same text | 8 | results equal (as JSON values) the document results | barrier | 1 s |
| ts17 | TS-6 | one result `Value` (objects, strings from foreign input with lazy ASCII flags) serialised and converted by 4 scoped threads at once | 4 | every serialisation equals the single-threaded one | barrier | 0.2 s |
| ts18 | TS-7 | the whole differential corpus, compiled once, 8 threads, each in a different rotation, `Document` and `serde_json` input | 8 | every pair equals the golden result | barrier; rotation per thread | 8 s |
| ts19 | TS-7 | the corpus through `compile_reference` and the specialised compiler, both evaluated concurrently | 8 | the two agree and equal the golden results | barrier | 8 s |
| ts20 | TS-8, TS-13 | `$eval` with shared texts (cache hits), per-thread texts (misses), more distinct texts than the cache holds (eviction by other threads), nested `$eval`, `$eval('$id')` with per-thread bindings | 8 | golden results; each thread sees its own `$id` | barrier | 2 s |
| ts21 | TS-8 | thread A re-registers `$f` (result 1, then 2) while 7 threads evaluate `$eval('$f()')` and `$f()` | 8 | results are only 1 or 2 while A registers; after A reports completion every thread sees 2 | channel / barrier after the registration | 1 s |
| ts22 | TS-9 | one expression with linear-time and backtracking regex literals (`$match`, `$replace` with a function, `$split`, `$contains`), 8 threads, different inputs | 8 | golden results | barrier | 1 s |
| ts23 | TS-10 | `$toMillis` / `$fromMillis` with 12 pictures (more than the 8 cached per thread) and time zones, 8 threads in different orders | 8 | golden results | barrier | 1 s |
| ts24 | TS-11 | `$millis()` read 2,000 times per evaluation and `$now()`, 8 threads, many evaluations | 8 | one distinct value per evaluation; `before <= value <= after` of that evaluation | wall clock read around each call | 1 s |
| ts25 | TS-12 | `$random()` x 1,000 and `$shuffle([1..50])` per evaluation, 8 threads | 8 | values in `[0, 1)`; no repeat within an evaluation; first values of all evaluations distinct; shuffle is a permutation | probability of a false failure below 2^-40 | 1 s |
| ts26 | TS-13 | half the threads bind `$secret`, half do not; both evaluate the same expression (`$secret`, `$eval('$secret')`, a block-local `$x`) | 8 | unbound threads always see `undefined`; bound threads their own value | barrier | 0.5 s |
| ts27 | TS-14 | thread A: an expression with a 50 ms timeout that loops (`D1012`), repeatedly; threads B: an unlimited expression of deep comparisons, `**` and serialisation over 40,000 objects, run until A is done | 4 | A always `D1012`; B always the golden result | barrier; B runs until A has finished all its timeouts | 1 s |
| ts28 | TS-14 | one expression with a timeout: long inputs on one thread time out, short inputs on others succeed in the same time span | 4 | long: `D1012`; short: golden | barrier | 2 s |
| ts29 | TS-14 | arena limit: A exceeds 1 MiB (`D1014`) while B, unlimited, allocates about 30 MB | 4 | A `D1014`, B golden | barrier | 1 s |
| ts30 | TS-14 | depth limit: A with `max_depth` 50 (`D1011`), B unlimited recursion 500 deep | 4 | A `D1011`, B golden | barrier | 0.5 s |
| ts31 | TS-14 | stack guard per thread: the same expression (non-tail recursion 3,000 deep) on a 512 KiB thread and on 32 MiB threads at once | 3 | small thread `D1011`, large threads the golden result | barrier | 1 s |
| ts32 | TS-14, TS-15 | thread A repeatedly trips the stack guard (comparison of two 100,000-deep arrays: `D1011`); threads B evaluate small deep comparisons and flattenings | 4 | A `D1011`; B never voided (golden) | barrier | 2 s |
| ts33 | TS-15, TS-16 | a native panics during an evaluation with a 30 ms timeout; after the deadline, the same thread runs an unlimited long walk; also after a timeout and a stack trip | 1 (+ watchdog) | the walk gives the golden result (no stale deadline, no stale trip record) | the deadline is waited out by polling the clock | 0.5 s |
| ts34 | TS-16 | a native that returns an error for some arguments; threads with failing and passing arguments at once | 8 | exact error codes on the failing threads, golden results elsewhere | barrier | 0.5 s |
| ts35 | TS-16 | a native that panics, called on 4 threads in a loop while 4 threads evaluate; afterwards compile, `register_function`, `$eval`, regex on all threads | 8 | the panic reaches only its caller (`catch_unwind`); the same `Scratch` evaluates correctly afterwards; others golden | barrier | 1 s |
| ts36 | TS-16 | the panicking native called from `$eval` code, from a `$replace` callback and from a `$sort` comparator | 4 | as ts35, for each construct | barrier | 1 s |
| ts37 | TS-16, TS-17 | documents of engine 2 given to expressions of engine 1 on some threads while others evaluate normally | 8 | `D1040` there, golden elsewhere | barrier | 0.5 s |
| ts38 | TS-17 | two engines on two thread groups: the same native name registered with different functions, ingest of different keys | 8 | each engine uses its own native; one engine's statistics do not move when only the other is used | barrier; statistics read before and after | 0.5 s |
| ts39 | TS-17 | 6 engines (more than the 4 cached per thread) used round-robin by every thread | 8 | golden results | barrier | 1 s |
| ts40 | TS-18 | expressions and `Engine` clones dropped on the main thread, one by one, while 8 threads evaluate other expressions of the engine | 8 | the evaluators' results stay golden | barrier + channel per drop | 1 s |
| ts41 | TS-18 | `Arc<Expression>` held by 8 threads, the main thread drops its handle, the last worker drops the expression | 8 | golden results; the `Weak` does not upgrade after the join | `Weak` | 0.5 s |
| ts42 | TS-18 | whole engines created, used and dropped on one thread (50 times), while 7 threads ingest and evaluate on their own engines | 8 | golden results everywhere (the per-thread caches purge dropped engines) | barrier | 2 s |
| ts43 | TS-19 | 8 threads ingest documents with many key sets (permutations, overlapping between threads), then evaluate pre-compiled expressions | 8 | every document serialises back to its input; field reads golden; shape and symbol counts equal a fresh single-threaded engine's | barrier; exact counts | 2 s |
| ts44 | TS-19 | more than 65,536 key sets across 8 threads (the shape cap) | 8 | `shapes_full`; shapes at most the cap; results and round trips correct (dictionary mode) | barrier | 3 s |
| ts45 | TS-19 | objects with computed keys built during evaluation on 8 threads (run-time shape budget) | 8 | golden results; `runtime_shapes` at most 4,096 | barrier | 1 s |
| ts46 | TS-20 | 4 threads, warm-up, then 2,000 more iterations each (paths, `$eval` with more distinct texts than the cache holds, regex, dates, ingest); live heap measured between phases | 4 | growth of the live heap at most 512 KiB | barriers between phases; child process | 5 s |
| ts47 | TS-20 | 200 short-lived threads (4 at a time) that ingest and evaluate (regex, dates, `$eval`, new keys) | 4 | live heap after the last join at most 1 MiB above the level after the first batch | joins; child process | 5 s |
| ts48 | NB-1 | A blocked in `$gate()` inside E1; meanwhile B compiles, evaluates E1 (another `Scratch`, a non-blocking argument), evaluates other expressions, ingests new keys, runs `$eval` and regex, `register_function`, `intern`, `stats`, `explain` | 2 | every step of B completes before A is released (`recv_timeout`); then A's result is correct | gate; timeout only as a failure detector | 1 s |
| ts49 | NB-1 | A blocked inside `$eval` code, B uses the same `$eval` text and new ones; A blocked inside a `$replace` callback, B uses the same regex literal of the same expression | 2 | as ts48 | gate | 1 s |
| ts50 | NB-1 | 7 threads blocked in the gate at once; the 8th does the work of ts48 | 8 | the 8th completes before any release; all 7 results correct after the release | gate counting 7 entries | 1 s |
| ts51 | NB-2 | A runs a loop stopped by a 2 s timeout (it announces itself through a native first); B does the work of ts48 | 2 | B completes while A is still running (A's finish flag unset); A ends with `D1012` | announcement native; A's flag | 2.5 s |
| ts52 | NB-2 | A compiles a block of 100,000 variable assignments; B compiles and evaluates small expressions meanwhile | 2 | B completes at least one compile + evaluation while A is still compiling (when A takes more than 100 ms; liveness only otherwise) | A's flag | 3 s |
| ts53 | NB-3 | A blocked in the gate inside E2; the main thread drops E1, an `Engine` clone, a `Document`, and a whole second engine, and B evaluates E3 meanwhile | 2 | every drop returns before A is released; A and B results correct | gate | 0.5 s |
| ts54 | TS-22 | a native that compiles, ingests, registers a function, and evaluates another expression and the calling expression itself (fresh `Scratch`), called from 4 threads | 4 | correct results, no deadlock (watchdog) | barrier | 1 s |
| ts55 | NB-4 | opt-in (`J2R_SCALING=1`): 1 vs N threads, same expression and different expressions, fixed work | N <= 8 | prints the speed-ups; asserts more than 1.3x with 4+ cores | fixed work per thread | 10 s (only when enabled) |
| ts56 | TS-21 (`cranelift`) | JIT expressions shared by 8 threads; half evaluate documents the kernels handle, half documents that deopt and `serde_json` input | 8 | equal to the closure path's golden results | barrier | 1 s |
| ts57 | TS-2, TS-21 (`cranelift`) | 8 threads compile JIT expressions at once (each its own code image) and evaluate them | 8 | golden results; `explain()` lists the kernel sites | barrier | 2 s |
| ts58 | TS-18, TS-21, NB-3 (`cranelift`) | JIT expressions dropped (code memory freed) while other threads run the kernels of other JIT expressions, also while one thread is blocked in the gate inside a JIT expression | 8 | golden results; drops return while the gate is closed | gate; channels | 1 s |
| ts59 | NB-1, TS-21 (`cranelift`) | A blocked in the gate inside an expression with kernels; B evaluates the same expression (kernels run), compiles new JIT expressions | 2 | B completes before the release; results equal the closure path's | gate | 1 s |
| ts60 | TS-21 (`cranelift`) | kernels whose field reads miss their inline caches on every thread (objects of different shapes and dictionary objects per thread) | 8 | equal to the closure path's golden results | barrier; per-thread rotation | 1 s |

Cases of `tests/threads.rs` (kept, not duplicated here): auto traits and `Scratch: !Sync` (with
ts01/ts02), one shared expression set on a shared document (16 threads), `Arc<Expression>` after
the `Engine` value is dropped, concurrent compile and ingest with unique and shared keys,
concurrent ingest of the same text, `$eval` with overlapping texts, inline-cache races over 6
shapes, a shared `serde_json::Value`, shared `Bindings`, `D1011` under concurrency.
`tests/jit.rs::concurrent_evaluation_of_one_jit_expression` and
`tests/regressions.rs::register_function_is_atomic` cover one JIT expression on 8 threads and
concurrent registration.

## 5. Runs

On 2026-12-23 (Windows 11 x86_64, rustc 1.97.1; Linux in a `rust:1.100.1` container, 8 CPUs):

| run | result |
|---|---|
| `cargo test --release --features conformance-tests --test concurrency`, 10 times (Windows) | 10 x 55 passed (10 to 18 s per run) |
| the same with `conformance-tests,cranelift`, 10 times (Windows) | 10 x 60 passed (10 to 19 s) |
| debug profile with `conformance-tests,cranelift`, 10 times (Windows) | 10 x 60 passed (24 to 41 s) |
| release, both feature sets, 10 times each (Linux x86_64, glibc) | 10 x 55 and 10 x 60 passed (4 to 6 s) |
| ThreadSanitizer: nightly, `RUSTFLAGS=-Zsanitizer=thread`, `-Zbuild-std --target x86_64-unknown-linux-gnu`, debug profile, `--test-threads=2`, ASLR off (`setarch -R`, container with `--security-opt seccomp=unconfined`), `J2R_TEST_TIME_SCALE=20` (Linux) | `concurrency` 55 passed, with `cranelift` 60 passed, `threads` 11 passed; no ThreadSanitizer report |

The ThreadSanitizer build instruments the crate and the standard library; the code generated by
Cranelift is not instrumented, so for ts56 to ts60 it checks the Rust side (compile, drop,
deopt, inline caches) only.
