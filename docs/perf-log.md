# Performance log (milestone 6 and after)

Nine entries: five optimisation passes (2026-11-14 to 2026-12-19), the correctness, security and memory
hardening passes with their final run (2026-12-20), the removal of the regressions those passes caused (2026-12-21), and the regression checks
of the last cleanups, the `fancy-regex` upgrade and the one-code-image JIT change (2026-12-21), and the single-pass path kernel (2026-12-21, the last section). Absolute times differ between entries (different days and machine load);
compare within an entry.

Rule (SPEC 8): every optimisation is measured, kept only with a recorded gain, otherwise reverted.
Conformance (`cargo test --features conformance-tests --test conformance --release`, 1686/1686) was re-run after each step.

Tool: `cargo run --release --example perf -- [filter] [--ab] [--serde] [--expr "<jsonata>" --input items]`
(`examples/perf.rs`): best-of-many 15-25 ms batches per case, `eval.doc` figure. `--ab` interleaves
the normal expression with `Engine::compile_reference` (generic closures only: no fast paths, no
operand fusion) in the same process, which cancels most machine noise. Raw outputs:
`benches/results/2026-11-14/perf/`.

**Noise warning.** The machine was busy with other Rust builds during these runs; absolute
numbers of untouched cases moved by +-20 % between runs. Only changes far outside that band, or
confirmed by the interleaved `--ab` mode, were kept. The published comparison (docs/benchmarks.md)
is a separate, later criterion run.

Baseline (before any change, us, `eval.doc`): family 68.6, family-reduced 63.8, orders/path 27.0,
orders/predicate 36.4, orders/aggregate 30.7, orders/map-filter 98.5, orders/sort 141.6, hof/map-sum 480,
hof/filter-count 445, string/build 544, string/split 1948, string/contains 835, regex/test 942,
group/sum 988, group/nested 2689, sort/desc 553, transform/update 3355, large/sum 76, large/projection 729.

## Kept

| # | change | before -> after | notes |
|---|---|---|---|
| 1 | **Signature validation without regex** (`runtime/lambda/signature.rs`: `validate_fast`, hand-written backtracking matcher over a symbol bitmask, stack buffer for the fixed-up arguments). The regex stays for error construction and as the oracle of a unit test that compares both on every symbol string up to length 5 for all built-in signatures | string/build 554 -> 390, string/split 1963 -> 1374, string/contains 836 -> 549, regex/test 917 -> 745, orders/map-filter 94 -> 69, family 69.6 -> 56.1 us | The "statically satisfied per call site" variant was not needed: the matcher costs a few ns and allocates nothing. The known-slow `items.(name & '-' & $string(qty))` shape is the `string/build` case. |
| 2 | **Fast value-mode paths** (`compile/fastpath.rs`): paths without stages/tuples/sort/group/`[]` keep a single item as a single item and build each step's output in one pass; plain field names are looked up inline (no closure call, no per-step `seq1`, no results vector, no second flatten vector). Same semantics as `run_path`; the generic code is the reference | `--ab` (vs generic, also without operand fusion): orders/path 31.9 -> 19.7, orders/predicate 88 -> 42, orders/aggregate 151 -> 41, hof/map-sum 605 -> 348, large/sum 82 -> 47, large/filter 325 -> 61 us | the `ref` column also lacks D8 operand fusion, so this is the sum of both |
| 3 | **Group-by without quadratic append** (`pathc::run_group`): jsonata `append`ed each item to the group's data array (copy per item, O(n^2) per group); now items are collected and the array is built once | group/sum 962 -> 186, group/nested 2700 -> 297 us | same result: first item kept as is, later arrays spliced, plain array |
| 4 | **Object constructor with constant keys** (`compile/fastpath.rs::fast_object`): for a non-array context item the grouping machinery (items vec, hash map, entries, pairs) is skipped and the object is built from a shape precomputed at compile time (`shape_for_keys`) when no value is undefined | large/projection 665 -> 190 us (ref 1264), family 50 -> 38 us | arrays/undefined input and duplicate/computed keys use the generic group code |
| 5 | **Sort**: flat memoised key table and one scratch buffer for all merge levels (same comparison sequence) | orders/sort 150 -> 82-91, sort/desc 530 -> 380-390, sort/multi 800 -> 700 us | |
| 6 | **Shortest number formatting via `ryu`** (`runtime/number.rs`) converted to the ECMAScript layout | 171 -> 108 ns per random non-integer incl. `String` allocation (examples/numfmt.rs) | Also a correctness fix: for exact ties between two shortest candidates (e.g. 2201368721681872.25) std `{:e}` gives `...873`'s neighbour `.3`, V8 and ryu give `.2` (even digit). A unit test checks ryu-based output against the old implementation on 400k values (identical except such ties, where lengths and round trip agree). |

Side fix found by the differential tests (not a performance change): `a[]` on `{"a":[]}` returned `[]` for a
`Document` input but *undefined* for a `serde_json::Value` input (foreign arrays were flagged SEQUENCE and
collapsed by `finish`); fixed in `pathc::run_path` (keep-singleton on foreign arrays no longer adds SEQUENCE).

## Second pass (2026-11-15): profiler-driven

Tools added: `examples/prof.rs` (flat sampling profiler for Windows: a second thread suspends the
evaluating thread, reads the instruction pointer and resolves it through `dbghelp` and the PDB;
`cargo run --release --example prof -- '<expr>' <input> [seconds]`) and `examples/allocs.rs`
(system allocations of one steady-state evaluation with backtraces). `samply` produced nothing on
this machine. Caveat: `prof` attributes inlined callees to the enclosing function and identical
closures are merged by the linker (ICF), so names are approximate; memory-bound cases
(`items[text]` over 2,000 scattered objects) look slow in any profile.

Machine as in the first pass (shared laptop, +-10 % noise). Every change below was checked with
`cargo test --release --features conformance-tests` (official suite 1,686/1,686 for both input kinds, differential
tests, thread and memory tests). **Note:** without `--features conformance-tests` the conformance test does not
run the suite.

| # | change | before -> after (us, `eval.doc`) |
|---|---|---|
| 7 | **`$var.name` fused operand** (`ops::Operand::VarField`, also accepts `VarUnbound`): a lambda parameter's field read no longer goes through the generic path code | hof/map-sum 290 -> 93, hof/filter-count 273 -> 88 |
| 8 | **Direct call hook** (`call::hook`): user lambdas without a signature skip `apply`/`apply_inner` and the thunk check unless the result is a function | hof/reduce 382 -> 239, hof/sort-fn 3,500 -> 2,700 |
| 9 | **Merge sort over one scratch buffer** (same split and merge rule, so the comparator sees the same call sequence) instead of a `Vec` per recursion level | hof/sort-fn 2,700 -> 1,900 |
| 10 | **`$map`/`$filter`/`$reduce` iterate in place** (no input `Vec` copy, output built once in the arena) | hof/map-sum 92 -> 72, map with a constant body 299 -> 206 |
| 11 | **Tail-call trampoline arguments on the stack** (was a `Vec` per iteration) | hof/tail-recursion 89 -> 62 |
| 12 | **Shape-preserving objects for `$clone`/`$transform`** (`Arena::object_like`, `object_merge`: no key hashing; `rebuild` returns unchanged subtrees; Fx hasher for the edit map) | transform/update 3,030 -> 720, `$clone($)` 1,400 -> 1,000 |
| 13 | **`normalise_15` fast exit**: a shortest round-trip form of at most 15 digits is already the answer (argument in the code, checked against the old code on 400k values) | `$clone`, `$string` of non-integers |
| 14 | **Built-in signature checks without a copy** (`Signature::accepts_as_is`): when every argument is already of an accepted type the original slice is passed on; the signature is resolved at compile time for statically known built-ins (was an `RwLock` + `HashMap` lookup per call) | `$exists(x)` in a filter 237 -> 183 per 2,000 calls, family 33 -> 30 |
| 15 | **Boolean predicates** (`PredCode::Bool`): comparison / `and` / `or` / `in` predicates skip the numeric-index handling | orders/predicate 39 -> 34 |
| 16 | **`$round` without strings**: the decimal shift formats on the stack with `ryu` (`shift_decimal`, checked against the string-based original on 300k values); `$string`, `$join`, `&` chains, `$distinct` allocate from the arena | system allocations in one family evaluation: **81 -> 0**, family 27.5 -> 22.4 |
| 17 | **Fused aggregates** (`compile/fuse.rs`, SPEC D9): `$count`/`$exists` over `$var[boolean predicate]` and `$count`/`$sum`/`$max`/`$min`/`$average` over `$var.field` in one loop, for arrays of objects with finite numbers; anything else falls back to the generic code | family 21.5 -> 16.9, reduced 21.3 -> 15.2 |
| 18 | **Context item operand and integer `%`** (`Operand::Context`, `js_rem` without `fmod` for integers) | large/numbers 327 -> 258 |
| 19 | one-byte `$split` separator via `split(char)`; string/number equality without `view_eq` | string/split 976 -> 890 |

Totals of this pass (same machine, `eval.doc`, us): family 35.0 -> 16.8, family-reduced 29.9 -> 15.2,
orders/map-filter 66 -> 44, hof/map-sum 290 -> 72, hof/filter-count 273 -> 81, hof/reduce 383 -> 232,
hof/tail-recursion 264 -> 62, hof/sort-fn 3,170 -> 1,850, string/build 285 -> 206, string/contains
368 -> 238, regex/test 479 -> 359, transform/update 3,030 -> 722, large/numbers 370 -> 258.

### Third pass (2026-11-15): remaining spec items

| # | change | before -> after (us, `eval.doc`, noise +-10 %) |
|---|---|---|
| 20 | **Frame reuse for lambdas that cannot capture their frame** (`ir::may_capture_frame` proves the body has no closure, thunk, transform, partial, `$eval` site or tuple-mode path; `Closure::spare`/`busy`; a recursive call finds the frame busy and allocates its own). Also stops the arena growing by one frame per call in `$map`/`$sort`/`$reduce` loops. Gated by the fast-path flag, so the differential tests compare against a build that never reuses | hof/sort-fn 1,850 -> 1,600, hof/reduce 222 -> 199 |
| 21 | **Fused aggregates over any chain of plain names** (`fuse.rs`, SPEC D9): `$sum(items.price)`, `$count(Account.Order.Product.Price)`, `$sum($v.a.b)`, and `$count`/`$exists` over `field[pred]`; contexts rooted at the input or a variable | large/sum 48 -> 16 (Java 17.5), orders/aggregate 27 -> 21 |
| 22 | **Step stages in the fast path** (`a[0].b`, `Product[Price > 50].ProductID`): filters are applied per input item before flattening, as `eval_step` does | orders/predicate 34 -> 21 (Java 31), orders/path 16.7 -> 14.7 |
| 23 | **Boolean built-in predicates** (`$contains`, `$exists`, `$not`, `$boolean`) use the boolean filter loop; a non-boolean result (a shadowed built-in returning a number) makes the whole filter run the general code | string/contains 250 -> 216 |
| 24 | **Direct index `x[3]` / `x[-1]`** on an array (no one-item sequence built) | large/index 0.3 -> 0.2 us |
| 25 | **Group-by**: scan up to 8 groups instead of hashing (randomised hasher kept for larger group counts), accumulators and item list in the arena | group/sum 179 -> 147, group/nested 296 -> 218 |

Scan fusion across statements (D9, second half): **not adopted**. After the above the family profile is flat
(largest entries: path closure 15 %, binary operators 10 %, call dispatch 8 %, fused loops 5 %); the aggregate loops
that scan fusion would merge are about 10 % of the evaluation, so an upper bound of a few percent, for a rewrite
with the Java port's restrictions (not under lambda or conditional, single binding, minimum group size). Revisit if
the fixture grows. A general stream mode (D5) is likewise only partly done: it exists as the fused aggregates and the
boolean filter loop; the per-item cost that remains is closure dispatch, not sequence building.

### Fourth pass: what was still behind the Java port

Profiles with `examples/prof.rs` showed the builtin call path and the sort machinery as the costs left. Same
machine, `eval.doc`, us, best of runs (noise +-10 %):

| # | change | before -> after |
|---|---|---|
| 26 | **Call arguments and the built-in callee evaluated inline** (`CallCode`: arguments are `Operand`s, so constants, variables and plain field names cost no closure call; a statically known built-in is read without going through its closure). A trivial built-in per item had cost about 70 ns, mostly in these layers | `$count(items[$exists(id)])` 156 -> 68; string/contains 241 -> 135 (Java 57), string/build 208 -> 137, string/split 904 -> 613, regex/test 375 -> 280 |
| 27 | **Comparator lambdas compiled to a direct check** (`CmpSpec`, `Ctx::fast_cmp`): `function($l,$r){ $l.f OP $r.g }` for numbers and strings; any other operand type, a missing field or an error runs the real call. The merge order is untouched | hof/sort-fn 1,630 -> 930 (Java 311); sorting 2,000 objects by a field about 270 |
| 28 | **Order-by with precomputed keys** (`sort_by_keys`): when every key is a finite number or string (or undefined), the stable standard sort over the keys gives the reference's order; otherwise the original merge sort runs, so errors keep their order. Gated by the fast-path flag | orders/sort 67 -> 56, sort/multi 565 -> 430, sort/desc 291 -> 184 (Java 323) |
| 29 | **Tail call of a built-in without a thunk** when the built-in is not shadowed and its arguments already satisfy the signature (otherwise the thunk is built as before) | orders/map-filter 36 -> 28 (Java 21) |
| 30 | **Missing optional parameters padded on the stack** (`Signature::accepts_padded`): `$string(x)`, `$substring(s, 1)`, `$round(x)` no longer go through the general validator. An oracle test compares `accepts_as_is` / `accepts_padded` with the real validation for every built-in signature and every combination of up to four argument types | string/build 176 -> 137 (together with 26) |
| 31 | `$var.name[pred]` accepted by the fused `$count`/`$exists` | no measurable change (map-filter is dominated by 29) |

Tried and reverted: evaluating `?:` branches and `:=` right-hand sides as inline operands (no change, 65 vs 65 us on
tail recursion and family).

Still behind the Java port (earlier run) after this pass: hof/sort-fn (about 3x), string/contains (about 2.4x, memory
bound: four dependent loads per item), family fixture (about 1.4x), group/nested (1.4x), hof/tail-recursion (1.6x),
string/split (1.1x).

### SPEC `(measure)` decisions (2026-11-15)

| item | measurement | decision |
|---|---|---|
| Inline cache vs plain per-shape lookup (D3) | 7-key objects: no difference (family 15.3 vs 15.6 us, orders/aggregate 23.5 vs 22.8, large/filter 47.2 vs 50.0). 60-key objects: `items[k57 > 100]` **18.3 vs 27.6 us** (the plain lookup binary-searches), `$sum(items.k50)` 41.0 vs 42.3 | **kept**: free on narrow objects, 34 % on wide ones |
| Foreign (`serde_json`) variants compiled in vs out (D17, risk table) | interleaved best of 3, `--no-default-features` build: family 15.2 vs 14.2, orders/path 16.7 vs 14.3, orders/predicate 33.3 vs 25.6, orders/aggregate 27.0 vs 19.1, large/filter 47.8 vs 41.4, hof/map-sum and group/sum level. Walking native arrays as plain slices in the hot loops (`for_each_item!`) cut the gap: orders/aggregate 27.0 -> 21.2 (19.1 without), orders/path 16.7 -> 15.5 | **kept** (it is the SPEC'd second input kind); remaining cost about 5 to 25 % on path-heavy cases. The library now also builds without the feature (a missing `cfg` in `ops::strict_eq` broke that build; CI checks it) |
| Field-run fusion `a.b.c` into one closure (D8) | already the case: `fastpath::run_fast` evaluates a run of plain field steps in one closure (inline lookup, no call per step); the JS port's revert does not apply | nothing further to do |
| Kind-driven specialisation (D7) | partial: statically boolean predicates (`PredCode::Bool`), fused operands (constants, slots, context item, `$var.field`, context field), `&` chains flattened | extending to proven numeric operands was not measured; the numeric fast path in `ops::binary` is already two tag checks |

Tried and reverted: four inline slots in `Frame` (one allocation instead of two): no measurable gain
and a larger frame per call, which costs memory on deep recursion.

Not done: stream mode (D5) in general, scan fusion across statements, frame recycling for lambdas
whose frame cannot escape (hof/sort-fn is still about 5x the Java port; per call about 14 ns), and the
regex built-ins.

## Rejected / reverted

* **`rebuild` without copying unedited subtrees in `$transform`**: transform/update 3.35 ms -> 4.0 ms (noise level, no gain: the benchmark edits every item). Reverted.
* **samply sampling profile**: `samply record` hung on this machine (ETW); no profile was used. Decisions above come from interleaved A/B timings and the per-construct microbenchmarks (`--expr`).

## Not done after the first pass (historical; most items were done in later passes)

* **Stream mode (D5), fused aggregates / scan fusion (D9), kind-driven specialisation (D7), field-run fusion**:
  not attempted. Measurements indicate the remaining per-element costs are the closure call per element
  (~35 ns per lambda call: hook -> apply -> run_closure, frame of two bump allocations) and the sequence
  building of path steps; `$sum(items.price)` is already 23 ns per item, so fusion would at best halve a few
  micro-cases. The lambda call path and `$map`/`$filter` (in `runtime/builtins`: `items()` copies the array into a
  `Vec`) are the next candidates.
* **Regex / string built-ins** (`regex/replace` 6.6 ms, `regex/match` 3.3 ms, `string/split` 1.3 ms per 2000 items):
  dominated by the built-in implementations in `runtime/builtins/string`, not touched.
* Inline-cache vs plain lookup and the foreign-variant overhead were not measured separately.
* Differential tests: `tests/differential.rs` (specialised vs `compile_reference` over 15 inputs x ~250 expressions, and
  `Document` vs `serde_json::Value` input for the same expressions).

## Fifth pass (2026-12-19): Cranelift option, measured against jsonata-core 2.3.4

Measurement: eval-only, `Document` input, the geometric mean over the 31 cases and the two family cases (`family/analytical`,
`family/analytical-reduced`) against `jsonata-core` **2.3.4** (re-pinned from 2.2.14). Tool: `examples/ratio.rs`
(`cargo run --release --features cranelift --example ratio -- --both`): ours, ours with `with_cranelift(true)` and jsonata-core are timed
**interleaved** in 10 ms batches (an earlier non-interleaved version showed 20 % drift between columns and was fixed first); each case's
answer is checked against jsonata-core before timing.

New: the Cranelift option, `CompileOptions::with_cranelift(true)` (feature `cranelift`, Rust 1.97 for the Cranelift 0.138 crates). Native *kernels* are generated for
the loops the closure compiler already fused; they only read the input and report *deopt* on anything unusual (foreign `serde_json` node,
array-valued field, non-finite number, type error, ...), after which the existing Rust code for the same site runs, so results and error
codes are the closure path's. Layout assumptions (`Value` `repr(u8)`, `ArrayData`/`ObjectData`/`StrBox` `repr(C)`, shape id offset) are
verified against live instances by `jit::layout::probe` before the first kernel is built; if it fails the JIT stays off.

| # | change | before -> after (us unless noted; interleaved, noise +-10 %) |
|---|---|---|
| 32 | **Lazy clock** (`Ctx::now`): `SystemTime::now()` only when `$now`/`$millis`/`$fromMillis`... ask | orders/field 169 -> 112 ns, large/index 238 -> 190 ns |
| 33 | **Regex without captures** (`regex_exec`: `find_at` when the pattern has no groups) | regex/replace 7.5 -> 3.9 ms, regex/match 2.8 -> 1.8 ms, regex/test 313 -> 181 us |
| 34 | **Order-by on numeric keys** (`sort_numeric_keys`: order-preserving `u64` keys + original index, `sort_unstable`) | sort/desc 227 -> 140, orders/sort 80 -> 48, sort/multi 500 -> 390 |
| 35 | **JIT chain aggregates** (`jit/chain.rs`, `$sum/$count/$max/$min/$average` over `a.b.c`) | large/sum 15.6 -> 4.3 (3.7x) |
| 36 | **JIT counting filters** (`jit/expr.rs`; expression subset: fields, constants, variables, + - * / %, comparisons, and/or, unary minus). Also: `filter_source` now accepts the stage-form `name[pred]` (the lowering puts the filter in `Step.stages`; the Rust fused filter never matched it before) | large/filter 44 -> 10.8 (4.1x), large/numbers 217 -> 99 |
| 37 | **JIT lambda bodies for `$map/$filter/$reduce`** (`jit/hof.rs`; map/filter write into an arena buffer, reduce keeps the accumulator in registers) | hof/map-sum 77 -> 17, hof/filter-count 76 -> 10, hof/reduce 229 -> 29, large/range 271 -> 57 |

Status after #37 (jsonata-core 2.3.4, ratio.rs): closures only geomean **5.88x**; with `with_cranelift(true)` **8.31x**, family 10.5x / 12.2x.
Test gates after each step: official suite 1,686/1,686 for both input kinds in default and `J2R_CRANELIFT=1` (JIT) mode, differential,
`tests/jit.rs` (JIT vs closures over ~1,400 expression/input pairs incl. deopt cases), threads, memory. NB: do not run a bare
`cargo test` on this machine (the `crates_conformance` target loads the memory-hungry `jsonata` crate and gets the run killed).

| 38 | **JIT `chain.(expr)` leaf** (`$sum(a.b.(c * d))`: the chain kernel evaluates a kernel expression on the objects at the end of the field chain) | orders/aggregate 24.5 -> 4.5 (5.4x) |
| 39 | **Fused group-by with aggregates** (`fuse.rs::GroupFast`, closure code, no JIT needed): `x{key: $agg(f)}` and `x{key: {"k": $agg(f), ...}}` in one pass with per-group accumulators; any non-object item, non-string key or non-number value falls back to `run_group` (pure reads, so exact). Scratch in the arena (the first version used `Vec` and broke `steady_state_zero_system_allocation`) | group/sum 138 -> 36 us, group/nested 208 -> 38 us |
| 40 | **Plain-name order-by keys read through the inline cache** (`pathc::NameKey`) instead of two closure layers per key | sort/desc 139 -> 55 us, orders/sort 48 -> 20 us, sort/multi 400 -> 213 us |

**Result of the pass** (`benches/results/2026-12-19/ratio/final-500ms.json`, interleaved, 500 ms per implementation and case, jsonata-core 2.3.4):
geomean over 31 cases **7.06x** closures only, **10.55x with `with_cranelift(true)`**; `family/analytical` 9.4x / **10.5x**, `family/analytical-reduced` 10.6x / **12.0x**
(closures / `with_cranelift(true)`); run-to-run noise is about 5 %. Smallest ratios with the option: orders/path 1.9x (core needs only 27 us), regex/replace 2.4x
(time is inside the `regex` crate), string/length 3.2x, orders/field 4.2x, orders/predicate 4.8x, string/contains 5.8x, regex/match 5.2x, regex/test 6.8x,
orders/sort 6.0x, hof/tail-recursion 9.3x, string/split 9.4x.
Not done: a single-pass path flattening / filter-collect kernel (orders/path, orders/predicate), criterion columns for the JIT (`ratio.rs` is the
with/without comparison), a cached `current_stack_low()`.
Found and rejected: the apparent `hof/sort-fn` regression (0.78x) was measurement noise (1.00x over three 2 s runs).

## Sixth entry (2026-12-19 to 2026-12-20): hardening passes and the final run

After the fifth pass seven hardening passes followed (JIT, compiler, value layer, built-ins, security, memory, and
follow-ups of an audit of the `unsafe` code they added). They were correctness, security and memory fixes, not optimisations, so the question for this log is whether they cost
evaluation speed. Each pass ran `examples/ratio.rs` before and after (`J2R_MS=300`, interleaved, the core/ours
ratio being the comparable figure because the laptop's absolute speed drifted by up to 30% between runs) and
re-checked moved cases alone:

| pass | geomean closures, before -> after | with Cranelift | cases re-checked |
|---|---|---|---|
| 1 (JIT fixes) | not measured (no per-element change; one length assert per kernel call) | | |
| 2 (compiler fixes) | not measured (one stack-address compare per call, path, group, block, conditional) | | |
| 3 (value layer: keyed hashing, caps, stack bounds cache) | 6.86x -> 6.82x | 10.25x -> 10.33x | string/length, transform/update, orders/predicate: noise; ingest within 0-5% |
| 4 (built-ins) | string / regex / sort family geomeans 7.21x / 4.28x / 9.45x -> 7.42x / 4.22x / 9.85x | | regex/replace: noise |
| 5 (security: arena allocation limit, `catch_unwind`, walk budget, `$eval` caps) | 6.71x -> 6.79x | 10.07x -> 10.29x | hof/sort-fn: noise (six re-runs); string/contains and regex/test +10-13% in a first run, removed by skipping the host-native result check for the crate's own built-ins |
| 6 (memory: in-place accumulators, pending-slot tail calls, arena-backed temporaries) | 6.86x -> 6.95x | 10.27x -> 10.40x | hof/tail-recursion 9.8x -> 10.8x (pending-slot tail calls), string/build 10.6x -> 11.1x (in-place accumulators); an eager-operand design was kept after a lazy one cost 20% on large/range |
| 7 (unsafe audit follow-ups) | spot checks: hof/reduce, hof/tail-recursion, large/range at or above pass 6 | | |

What the fixes add per evaluation, by design: one arena allocation-limit set and reset, one `catch_unwind`
(zero-cost on the non-panicking path), a save and restore of the stack-trip record and the walk budget, and one
cached stack-bounds read. Per node or call: one stack-address compare at calls, paths, groups, blocks,
conditionals and constructors (plain field chains pay nothing). Per container in value walks: one thread-local
countdown. Static built-in calls are unchanged; host-native calls add one compare.

**Final run** (`benches/results/2026-12-20/ratio/final-500ms.json`, `J2R_MS=500`, interleaved, `Document` input,
jsonata-core 2.3.4): geometric mean over 31 cases **6.97x** closures only (2026-12-19: 7.06x) and **10.65x** with
Cranelift (10.55x); `family/analytical` 9.4x / 10.5x (unchanged), `family/analytical-reduced` 10.8x / 12.0x
(10.6x / 12.0x). The machine was about 36% slower in absolute terms during this run (geomean of the
jsonata-core times 1.36x the 2026-12-19 run, ours 1.38x), so only the ratios are comparable. **No hot-path
regression beyond run-to-run noise** (corrected by the seventh entry: a same-binary A/B found 7-9% on
call-heavy and sub-microsecond cases, since removed): 18 of 31 closure ratios went up and 13 down (19 and 12 with Cranelift). The largest moves:

| case | 2026-12-19 | 2026-12-20 | reading |
|---|---|---|---|
| hof/sort-fn | 21.6x | 28.6x | noise (this case swung 16.6-23.6x within pass 6) |
| string/split | 9.4x | 13.6x | the jsonata-core side swings 7.3-11.7 ms between runs |
| transform/update | 14.7x | 17.2x | |
| large/projection | 6.3x | 8.7x | |
| hof/tail-recursion | 9.3x | 10.4x | pending-slot tail calls |
| orders/field | 4.2x | 3.2x | 192 ns per evaluation; the fixed per-evaluation work listed above is a few tens of ns, visible only on sub-microsecond cases |
| large/sum | 4.2x | 3.2x | closures only; with Cranelift 15.3x -> 13.2x; not seen in the pass-level A/B runs (passes 5 and 6 reported it within 5%) |
| large/index | 14.4x | 4.2x | the jsonata-core time moved 2.6 us -> 1.1 us while ours moved with the machine (182 -> 265 ns); a 265 ns case is dominated by per-call costs on both sides |

The per-case table is in `benchmarks.md`, section "Final run 2026-12-20". Test gates of every pass: official suite
1,686 / 1,686 in both input kinds, in default and `J2R_CRANELIFT=1` mode, plus every other test target
(`test-results.md`).

## Seventh entry (2026-12-21): regressions of the hardening passes, found and removed

**Method.** The tree before the hardening passes (copy of 2026-12-19, package renamed) and the current tree were linked into
**one binary** (same profile: fat LTO, one codegen unit) and timed interleaved in 10 ms batches, best batch,
1 s per case and column, columns rotated each round, answers checked equal first; three runs per measurement.
This removes the day-to-day drift that made the sixth entry's ratio comparison inconclusive. Profiles came from
the `examples/prof.rs` sampler embedded in the same binary (one implementation per run).

**Before** (median new/old time, closures; Cranelift in brackets): >5% slower in all three runs: string/build
1.09 (1.12), string/contains 1.08 (1.08), regex/test 1.07 (1.07), orders/field 1.07 (1.07), large/index 1.07
(1.08); borderline string/split 1.04 (1.06). **large/sum, orders/field and large/index of the sixth entry**:
large/sum was not slower at all (1.00; its ratio drop was the jsonata-core side); the other two lost ~10 ns.

**Causes** (sampler, old vs new on the same case):
* `CallCode::run` was split by the hardening passes into `run` + an out-of-line `dispatch` + an out-of-line
  `compile::builtin_value` (the shadowing check, now also with a by-name lookup for `$eval` code): two extra
  calls per built-in call (string/contains: 36% -> 40% of samples in those three functions).
* `concat_n` (n-ary `&`) evaluation-order fix used an iterator chain per operand: its self time went 7.5% -> 12.5%
  of string/build.
* Per evaluation: `Expression::run` grew by ~10 ns (stack-record save/restore, allocation-limit set/reset, the
  `catch_unwind` frame, a larger `Ctx`), while the global-name slice was still built by growing an empty bump
  vector (a reallocation each evaluation, 3.5% of orders/field before and after).
* Not causes: the walk budget, `check_output`, `Scratch::reset` bookkeeping and `Arena::used_bytes` did not show
  in any profile above 1%.

| # | change (kept unless noted) | A/B, median new/old (closures) |
|---|---|---|
| 41 | `builtin_value` hot path `#[inline(always)]`, the `$eval` by-name lookup `#[cold]` out of line; `dispatch` `#[inline(always)]` with the `$eval` call-site variant moved to a `#[cold]` `dispatch_eval` | string/contains 1.08 -> 1.00, regex/test 1.07 -> 1.02 |
| 42 | `concat_n` straight-line (operands 0 and 1 evaluated, then converted, then one at a time: same order and positions as before) | string/build 0.90 -> 0.83 (ablation: without it 0.90) |
| 43 | global-name slice allocated once (`alloc_slice_fill_iter`; sized `Vec` with bindings) | orders/field 1.07 -> 0.96 with 41-44 |
| 44 | `$uppercase` / `$lowercase` of ASCII text in the arena (was a `String` per call, about 10% of string/build in `RtlFreeHeap`/`RtlSizeHeap`) | string/build 1.00 -> 0.83 (ablation) |
| 45 | **plain field step over a native array inlined into the path loop** (`fastpath::run_fast`: cached shape-slot read in the loop instead of `fast_item` -> `lookup` -> `object_get_cached`, three calls per item; same `finish` semantics, cons arrays pushed whole, everything else on the general code) | orders/path 0.99 -> 0.41, string/length 0.99 -> 0.63, orders/predicate 1.01 -> 0.80, orders/aggregate 0.99 -> 0.87 |
| - | rejected: one thread-local access instead of two for the stack-trip record around the root call | orders/field 0.96 with and without (noise): reverted |

No protection was removed or weakened: every check added by the hardening passes still runs at the same points (stack
guards, allocation limit, `catch_unwind`, walk budget, output caps); the changes are inlining, a cold split, an
allocation pattern and a loop specialisation. Memory: #44 removes a system allocation per `$uppercase` /
`$lowercase` call; `memory` and `threads` targets pass.

**After** (three runs, median new/old against the tree before the hardening passes, closures / Cranelift): no case slower than
1.03; family/analytical 0.97 / 0.97, orders/field 0.96 / 0.97, large/index 0.94 / 0.94, string/build 0.83 / 0.83,
string/contains 1.00 / 1.00, regex/test 1.02 / 1.02, transform/update 1.03 / 1.01, string/split 1.02 / 1.00,
orders/path 0.41 / 0.41.

**Run against jsonata-core** (`benches/results/2026-12-21/ratio/final-500ms.json`, `J2R_MS=500`): geometric mean
**7.36x** closures only (2026-12-20: 6.97x), **10.96x** with Cranelift (10.65x); `family/analytical` 10.0x (9.97x)
/ 11.0x, `family/analytical-reduced` 12.4x / 13.8x; orders/path 1.8x -> 4.4x, string/length 3.2x -> 5.7x,
orders/predicate 4.6x -> 6.1x. Table: `benchmarks.md`, "Run 2026-12-21".

Still open for orders/path and orders/predicate: the remaining time is the per-item pointer chase through the
document (object header -> shape -> value slice) and the intermediate step arrays; a single-pass collect into the
final array would save the latter only (not tried).

## Eighth entry (2026-12-21): cleanups, fancy-regex 0.21, one code image per JIT expression

Not optimisations; checked for regressions because they touch the regex engine and the kernel call path. All
A/B runs: `J2R_MS=300 ratio --both <filter>`, two release binaries run alternately, three rounds, medians.

| change | measured |
|---|---|
| Cranelift `*_imm` builders replaced by their non-deprecated equivalents (`icmp_imm_s`, `iadd_imm_s`, `band_imm_u`, `bxor_imm_u`, `ishl_imm_u`, `ushr_imm_u`): each is the same generated wrapper with the same sign/zero-extension flag, so the IR is identical | not benchmarked (identical code); 69 deprecation warnings gone |
| `fancy-regex` 0.14.0 -> 0.21.0 | closures: regex/test 234 -> 223 us, regex/replace 4.78 -> 4.53 ms, regex/match 2.31 -> 2.15 ms; string/build 140 -> 141 us, string/split 789 -> 818 us (within noise; the separator is not a regex), string/contains 178 -> 176 us, string/length 43.5 -> 42.9 us |
| Kernels finalized once per expression, late-bound entry (one acquire load per kernel call) | executable pages per expression (Windows, `VirtualQuery` probe): 1 kernel 1 -> 1, 5 kernels 5 -> 1, 16 kernels 16 -> 6, family fixture 38 -> 6. Compile time (`examples/compile_time.rs`, 4 interleaved rounds): family 15.6 -> 15.1 ms, 16 aggregates 10.1 -> 10.1 ms (no measurable change). Steady state, new/old medians closures / Cranelift: hof/* 0.97-1.02 / 0.97-0.99, orders/aggregate 1.01 / 1.02, large/sum 0.99 / 1.00, large/filter 1.00 / 1.01, family/analytical 1.01 / 0.96, family/analytical-reduced 1.00 / 0.93 |

`examples/compile_time.rs` gained a 16-kernel case ("16 aggregates").

**Run against jsonata-core on the final tree** (`benches/results/2026-12-21/ratio/final-after-cleanups-500ms.json`,
`J2R_MS=500`): geometric mean 7.42x closures only, 11.17x with Cranelift (entry 7: 7.36x / 10.96x);
`family/analytical` 9.6x / 11.2x, `family/analytical-reduced` 11.2x / 13.3x (entry 7: 10.0x / 11.0x and
12.4x / 13.8x). Both geometric means are within run-to-run noise of entry 7, and so are the family cases
(our times 14.8 / 13.5 us closures, within 2% of entry 7's 15.0 / 13.6 us; the jsonata-core side moved), so the
published figures (README, `benchmarks.md` "Run 2026-12-21") were left as they are.

## Java port re-run (2026-12-21, final tree)

No code change; the Java comparison of the fifth pass (2026-12-19, tree before the hardening passes) repeated on the final
tree with the same method (same jar, JVM flags, fixtures, statistic), three runs, medians
(`benches/results/2026-12-21/vs-java.md`, `benchmarks.md` "Java port, re-run 2026-12-21"). Java / ours geometric mean
**1.37x** closures, **2.04x** Cranelift (was 1.29x / 1.93x; per-run 1.32x to 1.44x and 1.97x to 2.14x); by Java's
minimum 1.08x / 1.61x (1.06x / 1.58x). Faster than Java on 20 / 22 of 31 (19 / 23). Gains from entries 7 and 8 show
against Java on orders/path (1.23x -> 2.56x), string/length (0.95x -> 2.15x), orders/predicate (1.41x -> 2.23x) and
string/build (0.71x -> 0.94x). Still behind Java: orders/field, large/index (fixed per-evaluation cost), string/contains
(0.48x), orders/map-filter (0.61x), hof/tail-recursion (0.74x), transform/update (0.79x), and the family fixture (0.63x;
our time unchanged at 15.1 us, Java's moved from 14.3 to 9.5 us with the same jar: JVM warm-up variance).

## Ninth entry (2026-12-21): single-pass path kernel and the cheapest remaining wins

Method: the tree before this entry, copied and renamed (`jsonata2rust_old`), and the changed tree linked into one
harness binary (same fat-LTO profile); per case the columns old / new / old+Cranelift / new+Cranelift are timed in
interleaved 10 ms batches (best batch, start column rotated, answers checked equal first), `J2R_MS=400`, three full
runs, per-case medians. A run with the same source on both sides gave single-run ratios between 0.90 and 1.08
(code layout), 3-run medians within about 4%; gains were kept beyond 10%, regressions above 5% were investigated.
Every kernel change was checked first against new differential tests (`tests/differential.rs`, 3 tests, 21,084
comparisons), which caught three deliberate mutations of the kernel (dropping the last-step raw-array rule, not
taking back streamed items when a boolean predicate turns out to answer a number, not counting an empty stage
result).

| change | measured (new / old, closures; median of 3 runs) |
|---|---|
| **Single-pass path kernel** (`fastpath::run_kernel`, design.md section 5): paths of 2 to 8 plain names with at most one stage per step, walked depth first straight into one output vector; literal index picked inline, boolean predicate streamed (taken back and rerun by `run_filter` if it answers a non-boolean), one fallible stage at most, so errors come in the generic order; tight loop for a stage-less last step over a native array | orders/predicate 0.61, orders/path 0.84, large/index 0.76, orders/field 0.78 (with the next two). First version 1.22 on orders/path (one recursive call per item for the last step, the raw last-step array spliced and then thrown away): fixed by the tight loop and by holding the first result back unspliced |
| Global frame borrows the expression's names when there are no bindings (no copy per evaluation) | `"s"` 0.84, `$` 0.85 (fixed cost about 35 -> 30 ns) |
| Lone plain name on one item read directly (no path loop) | `Account` 0.71; large/projection 0.78 |
| `$contains(x, "text")` and `$contains(x, /re/)` inline when the callee is the built-in itself (checked at run time, so a shadowing binding gets the full call) and the subject a string | string/contains 0.54, regex/test 0.62 |
| Cache hit of `Value::object_get_cached` inlined, miss out of line | large/sum 0.87, group/sum 0.91, group/nested 0.90, large/numbers 0.89, string/length 0.76 (with the single name); but lambda bodies with only slot operands 5-6% slower (large/range 1.06, hof/reduce 1.05) |
| Lean operand reader for operator closures without field operands (arithmetic, comparison, equality) | removes that regression: large/range 1.02, hof/reduce 1.02. Moving the field arms out of line everywhere instead cost hof/map-sum 1.06 and hof/filter-count 1.08 (rejected); leaving equality on the full reader cost large/numbers 1.16 |

All 31 cases, final tree against the tree before this entry: geometric mean **0.887** closures, **0.898** with
Cranelift; no case above 1.02 (hof/reduce 1.02, large/range 1.02, regex/replace 1.01). With Cranelift the numeric
kernels are unchanged (they bypass the closures); the closure-side gains carry over.

Not done: a Cranelift version of the path kernel (the closure kernel already removed the per-step sequences; what is
left is the per-item object/shape/slot reads and the predicate); further cuts of the fixed per-evaluation cost
(about 30 ns for a constant: stack bounds, stack-trip state, allocation-limit set and reset, `catch_unwind`, `Ctx`
and `Scratch` setup, each well under 5% of `orders/field`, all protections or bookkeeping that stay). Limits are not
touched: under limits a path's steps are guarded code, so the kernel, the single-name read and the inline
`$contains` are never used.

**Run against jsonata-core on the final tree** (`benches/results/2026-12-21/ratio/final-after-kernel-500ms.json`,
`J2R_MS=500`): geometric mean **8.55x** closures only, **12.52x** with Cranelift (entry 8: 7.42x / 11.17x);
`family/analytical` 10.4x / 12.7x, `family/analytical-reduced` 13.3x / 13.6x. The laptop was slower during this run
than during the A/B runs (orders/field 110 ns here, 83 ns in the harness), which affects both columns of the
interleaved ratio alike; the rise of the geometric means (+15% / +12%) matches the harness's 0.887 / 0.898.
