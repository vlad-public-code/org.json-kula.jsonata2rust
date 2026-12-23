# Benchmarks

> **Newest figures: section "Run 2026-12-21, after the single-pass path kernel"** (jsonata-core 2.3.4, closures and Cranelift, after perf-log entry 9: 8.55x / 12.52x), then **"Java port, re-run 2026-12-21"** (the Java port 1.0.7-SNAPSHOT against the tree before entry 9, three runs) **and "Run 2026-12-21"** near the end (jsonata-core 2.3.4, closures and the opt-in Cranelift kernels, after the regression fixes of perf-log entry 7), followed by "Final run 2026-12-20" (the tree right after the hardening passes) and "Update 2026-12-19" (first comparison with the Java port 1.0.7-SNAPSHOT, on the tree before the hardening passes; kept as history). The older tables below are the record of the 2026-11 runs: they used `jsonata-core` 2.2.14, the version pinned then.

Method of SPEC sections 8 and 8.1. Raw outputs of the run below are in `benches/results/2026-11-14/`
(`js_*.json`, `java_port.json`, `criterion/` estimates, `comparison_meta.json`, `comparison.log`, conformance JSON,
`summary.md`/`summary.json`, `machine.txt`).

## Header

| | |
|---|---|
| Date | 2026-11-14 |
| Machine | 11th Gen Intel Core i7-1185G7 @ 3.00 GHz (4 cores / 8 threads), 15.7 GB RAM, Windows 11 Pro 10.0.26200, laptop, no CPU pinning |
| Rust | rustc 1.97.1 (2026-07-14), cargo 1.97.1; bench profile = release, `lto = "fat"`, `codegen-units = 1`, `panic = "unwind"` |
| Existing crates | `jsonata` **0.0.0** (johanventer/jsonata-rust), `jsonata-core` **2.2.14** in the 2026-11 runs (re-pinned to 2.3.4 on 2026-12-19; default features, i.e. simd-json ingest), criterion **0.8.2**; all pinned with `=` in `[dev-dependencies]` |
| JS | node v24.14.1; reference `jsonata` 2.2.2 (a local jsonata-js checkout), jsonata2js 0.1.2 |
| Java | OpenJDK 21.0.10 (Temurin), jsonata-jvm-compiler from `target/jsonata-jvm-compiler-1.0.6-SNAPSHOT.jar` (the jar present in the repo; its pom says 1.0.7-SNAPSHOT), Jackson 2.21.2, `-Xms512m -Xmx2g`, default GC |
| jsonata2rust | measured 2026-11-16 (section "Results: jsonata2rust" below); the other tables are the 2026-11-14 run, taken before the evaluator existed |

`serde_json` note: `jsonata-core` enables serde_json's `preserve_order` feature, and cargo unifies features across the
dev-build, so in tests and benches `serde_json::Map` keeps insertion order. Nothing in the harness depends on key order.

## Methodology

* **Cases** (`benches/fixtures/cases.json`, 31): the shared family fixture (`family/analytical`, ~200 sub-expressions over the small
  company dataset, copied from the JS/Java ports, provenance in `benches/fixtures/README.md`), a **reduced** variant that
  all three Rust crates support (`family/analytical-reduced`), and 29 micro-benchmarks: path/predicate/aggregate/map/sort on
  200 orders (the JS port's `bench.js` shapes), higher-order functions, tail recursion, strings, regex, group-by, sort, transform,
  large arrays (2,000 objects, 10,000 numbers).
* **Same answer first**: before timing, each implementation's output is compared (deep equality, numbers by value, key order ignored)
  with `benches/fixtures/expected/<case>.json`, produced by the reference JS implementation. A crate that cannot run a case or
  gives another answer is **excluded** for that case, and listed (below and in `comparison_meta.json`). Exclusion is never a win.
  Fixture output is also checked **byte-identical** across ports: `node scripts/cross_port_check.js` (reference, jsonata2js, Java:
  all IDENTICAL for both family cases on 2026-11-14) and, once the evaluator exists, `cargo test --features conformance-tests --test cross_port`.
* **Compile once, outside the timed region**, for every implementation. `jsonata` (0.0.0) allocates everything in a never-freed bump arena,
  so each batch of 32 evaluations gets a fresh arena and a fresh compile *outside* the timer (otherwise memory grows without bound).
* **Two figures per implementation**
  * *evaluation only*: the implementation's fastest pre-parsed input form (`JValue` for jsonata-core; `JsonNode` in Java; a parsed
    object in JS). `jsonata` takes only JSON text and parses it inside `evaluate`, with no public pre-parsed entry point, so its
    "evaluation only" figure is a replica of `JsonAta::evaluate_timeboxed` minus the input parse, built from the crate's public items
    (still includes the crate's per-call binding of built-ins and parse of its chain helper, as `evaluate` does).
  * *end to end*: JSON bytes to JSON bytes (parse + evaluate + serialise).
  jsonata2rust will be reported for both input kinds (`doc` = `Document`, `serde` = `serde_json::Value`), per SPEC 8.
* **Statistics**: Rust uses criterion (30 samples, 0.5 s warm-up, 2 s measurement) and the table shows the median estimate.
  JS/Java harnesses: warm-up (0.3 s JS, 1 s Java), then 15 samples of about 50 ms each, median of the per-evaluation means. The JS reference
  `jsonata` has an async `evaluate`; each call is awaited, that being its API.
* **Also reported**: compile time, ingest, serialise (Rust crates), heap (a counting global allocator, enabled only around one-shot probes,
  never inside a timed loop: live bytes after compile, bytes added by the ingested input, peak during compile + ingest + evaluate + serialise).
  Process peak working set was not used.
* **Limits of the numbers**: one laptop, one run, other programs were idle but not pinned; short micro-benchmarks have noise of a few
  percent, medians of long ones less. Compile time of `jsonata-core` is parse only: its bytecode lowering happens lazily in the first
  evaluation (done before timing). Different languages' "evaluation only" boundaries are not identical (JIT'd ports cache compiled code,
  Rust crates build result trees that are dropped inside the timed region).

## Reproduce

    powershell -ExecutionPolicy Bypass -File scripts\run_baselines.ps1            # JS, Java, Rust crates, conformance, summary
    powershell -ExecutionPolicy Bypass -File scripts\run_baselines.ps1 -Ours      # also jsonata2rust (feature `conformance-tests`)
    cargo bench --bench comparison                                                # Rust part only
    J2R_BENCH_SKIP=jsonata cargo bench --bench comparison --features conformance-tests         # leave the memory-hungry `jsonata` 0.0.0 crate out
    J2R_BENCH_CASES=family,hof J2R_BENCH_FAST=1 cargo bench --bench comparison    # quick subset (not for publishing)
    node scripts\summarize_baselines.js benches\results\2026-11-14                # rebuild summary.md

Regenerate fixtures: `node benches/fixtures/generate.js`; expected outputs: `node benches/ports/bench_js.js --lib ref --write-expected`.

## Conformance context (SPEC 8.1)

Official suite jsonata 2.2.2, 1,686 cases, same runner (details in `conformance.md`):
`jsonata` 0.0.0 passes **767** (767 to 769 between runs); `jsonata-core` 2.2.14 passed **1,668** in the 2026-11-14 run (the other 18 were error-code mismatches).
jsonata2rust passes **1,686 / 1,686** (both input kinds; `cargo test --release --features conformance-tests --test conformance`).
Since 2026-12-19: `jsonata-core` re-pinned to **2.3.4** passes **1,674 / 1,686** (11 error-code mismatches and one wrong result, 0 panics; `conformance.md`).

## Headline observations, jsonata2rust (2026-11-16)

* Family fixture, evaluation only: jsonata2rust 20.7 us in this run's first slice (the machine was still warm from the build; the
  stand-alone `examples/perf` figure is 15.5 us) with `Document` input and 39.7 us with `serde_json`; `jsonata-core` 181 us, Java port
  11.5 us, jsonata2js 17.0 us, reference JS 733 us. jsonata2rust is faster than `jsonata-core` on all 31 cases (1.4x to 88x; about 9x on
  the fixture, 12x on `hof/map-sum`, 20x on `hof/sort-fn`, 88x on `transform/update`).
* Within about 1.7x of the Java port, or faster, on 26 of 31 cases. Faster than Java on 9: `orders/predicate`, `orders/aggregate`,
  `hof/map-sum`, `string/length`, `regex/test` (1.6x), `sort/multi`, `sort/desc` (1.6x), `large/sum`, `large/filter`.
* Java more than 1.7x faster on 5: `hof/sort-fn` (3.2x), `orders/field` (118 ns vs 48 ns), `string/contains` (2.5x), `large/index`
  (204 ns vs 79 ns), `family/analytical` (1.8x in this run, 1.35x stand-alone). Inputs to the next optimisation round.
* `serde_json::Value` input costs 1.0x to 3.7x the `Document` figure (largest on `large/*` and `hof/map-sum`, where every field read is a
  string-keyed lookup).
* Run-to-run noise: ratios against the Java / JS columns (an earlier run) carry 10 to 40 % tolerance.

## Headline observations (measured, 2026-11-14 run)

* Family fixture, evaluation only: Java port 12.3 us, jsonata2js 17.7 us, `jsonata-core` 161 us, reference `jsonata` (JS) 760 us.
  `jsonata` (0.0.0) cannot run the full fixture (excluded); on the reduced fixture: Java 10.5 us, jsonata2js 21.9 us, `jsonata-core` 296 us,
  `jsonata` 460 us, reference JS 937 us.
* `jsonata-core` is the faster Rust crate in most cases but is slower than the JIT-compiled ports (Java, jsonata2js) by roughly 10x on the
  fixture and 10-100x on higher-order functions; it is slower than the reference JS on `transform/update` (69.6 ms vs 12.7 ms) and about
  equal on `string/split`. Cases where another implementation is faster are published as measured and are inputs to milestone 6.
* `jsonata` ingest is part of every evaluation (e2e costs 41-661 ms on the 333 KB items and 49 KB numbers inputs) and its peak heap reaches 32 MiB to 398 MiB
  for the 2,000-object / 10,000-number inputs because the arena is never reclaimed during an evaluation.


## Results: jsonata2rust (run of 2026-11-16, after the fourth optimisation pass)

Rust crates and jsonata2rust: criterion medians, one run per slice (9 sequential runs of subsets of the cases,
`J2R_BENCH_CASES`; slices 6 to 9 with `J2R_BENCH_SKIP=jsonata`, because the `jsonata` 0.0.0 crate never frees its arena and the
automatic memory guard stopped three earlier full runs). Raw estimates: `benches/results/2026-11-16-q1` to `-q9`.
Java and JS columns: `benches/results/2026-11-15` (same machine, the day before, a different process run), so ratios across
columns carry run-to-run noise of 10 % or more, larger for the later slices (the machine was warmer: compare `large/sum`).
jsonata2rust passed the same-answer check on all 31 cases (no exclusions). `jsonata` 0.0.0 figures are in the 2026-11-14 tables below.

### Evaluation only (median per evaluation)

| case | jsonata2rust (Document) | jsonata2rust (serde_json) | jsonata-core | Java port | jsonata2js | reference jsonata (JS) |
|---|---|---|---|---|---|---|
| family/analytical | 20.7 us | 39.7 us | 181 us | 11.5 us | 17.0 us | 733 us |
| family/analytical-reduced | 16.9 us | 32.9 us | 172 us | 11.2 us | 26.9 us | 929 us |
| orders/field | 118 ns | 182 ns | 465 ns | 48 ns | 5.0 us | 2.5 us |
| orders/path | 22.8 us | 56.5 us | 81.6 us | 17.0 us | 18.0 us | 216 us |
| orders/predicate | 24.5 us | 62.8 us | 169 us | 31.4 us | 30.8 us | 1.04 ms |
| orders/aggregate | 27.6 us | 70.6 us | 255 us | 28.2 us | 35.2 us | 1.79 ms |
| orders/map-filter | 31.5 us | 59.4 us | 550 us | 21.2 us | 24.9 us | 1.53 ms |
| orders/sort | 59.5 us | 89.2 us | 550 us | 45.2 us | 79.1 us | 4.70 ms |
| hof/map-sum | 70.1 us | 203 us | 823 us | 93.3 us | 174 us | 7.23 ms |
| hof/filter-count | 82.7 us | 212 us | 976 us | 67.5 us | 124 us | 9.26 ms |
| hof/reduce | 282 us | 298 us | 1.76 ms | 214 us | 46.7 us | 14.69 ms |
| hof/tail-recursion | 66.9 us | 71.1 us | 670 us | 40.1 us | 37.3 us | 4.17 ms |
| hof/sort-fn | 988 us | 987 us | 20.38 ms | 310 us | 936 us | 161 ms |
| string/build | 134 us | 237 us | 1.90 ms | 107 us | 147 us | 5.97 ms |
| string/split | 701 us | 752 us | 7.06 ms | 553 us | 1.27 ms | 10.82 ms |
| string/contains | 140 us | 242 us | 1.02 ms | 56.6 us | 368 us | 4.81 ms |
| string/length | 54.1 us | 126 us | 191 us | 59.7 us | 93.2 us | 898 us |
| regex/test | 266 us | 373 us | 1.60 ms | 425 us | 160 us | 6.08 ms |
| regex/replace | 7.07 ms | 9.05 ms | 9.78 ms | 6.93 ms | 8.45 ms | 28.07 ms |
| regex/match | 2.65 ms | 2.76 ms | 10.18 ms | 2.42 ms | 841 us | 14.54 ms |
| group/sum | 154 us | 324 us | 447 us | 149 us | 133 us | 3.16 ms |
| group/nested | 238 us | 439 us | 468 us | 159 us | 129 us | 5.28 ms |
| sort/multi | 498 us | 655 us | 1.79 ms | 520 us | 1.06 ms | 49.69 ms |
| sort/desc | 197 us | 287 us | 519 us | 323 us | 355 us | 40.05 ms |
| transform/update | 719 us | 1.28 ms | 63.52 ms | 660 us | 4.34 ms | 13.23 ms |
| large/sum | 16.4 us | 61.0 us | 76.5 us | 17.5 us | 50.7 us | 680 us |
| large/filter | 47.7 us | 165 us | 255 us | 54.6 us | 108 us | 6.46 ms |
| large/projection | 169 us | 357 us | 1.14 ms | 152 us | 697 us | 9.13 ms |
| large/index | 204 ns | 289 ns | 876 ns | 79 ns | 126 us | 4.8 us |
| large/numbers | 254 us | 277 us | 813 us | 236 us | 166 us | 12.52 ms |
| large/range | 282 us | 285 us | 1.30 ms | 227 us | 220 us | 12.95 ms |

### How much slower the others are than jsonata2rust (Document input; below 1x = faster than jsonata2rust)

| case | jsonata-core | Java port | jsonata2js | reference jsonata (JS) |
|---|---|---|---|---|
| family/analytical | 8.7x | 0.6x | 0.8x | 35x |
| family/analytical-reduced | 10x | 0.7x | 1.6x | 55x |
| orders/field | 3.9x | 0.4x | 43x | 21x |
| orders/path | 3.6x | 0.7x | 0.8x | 9.5x |
| orders/predicate | 6.9x | 1.3x | 1.3x | 43x |
| orders/aggregate | 9.2x | 1.0x | 1.3x | 65x |
| orders/map-filter | 17x | 0.7x | 0.8x | 49x |
| orders/sort | 9.2x | 0.8x | 1.3x | 79x |
| hof/map-sum | 12x | 1.3x | 2.5x | 103x |
| hof/filter-count | 12x | 0.8x | 1.5x | 112x |
| hof/reduce | 6.2x | 0.8x | 0.2x | 52x |
| hof/tail-recursion | 10x | 0.6x | 0.6x | 62x |
| hof/sort-fn | 21x | 0.3x | 0.9x | 163x |
| string/build | 14x | 0.8x | 1.1x | 45x |
| string/split | 10x | 0.8x | 1.8x | 15x |
| string/contains | 7.3x | 0.4x | 2.6x | 34x |
| string/length | 3.5x | 1.1x | 1.7x | 17x |
| regex/test | 6.0x | 1.6x | 0.6x | 23x |
| regex/replace | 1.4x | 1.0x | 1.2x | 4.0x |
| regex/match | 3.8x | 0.9x | 0.3x | 5.5x |
| group/sum | 2.9x | 1.0x | 0.9x | 21x |
| group/nested | 2.0x | 0.7x | 0.5x | 22x |
| sort/multi | 3.6x | 1.0x | 2.1x | 100x |
| sort/desc | 2.6x | 1.6x | 1.8x | 203x |
| transform/update | 88x | 0.9x | 6.0x | 18x |
| large/sum | 4.7x | 1.1x | 3.1x | 42x |
| large/filter | 5.3x | 1.1x | 2.3x | 135x |
| large/projection | 6.7x | 0.9x | 4.1x | 54x |
| large/index | 4.3x | 0.4x | 618x | 24x |
| large/numbers | 3.2x | 0.9x | 0.7x | 49x |
| large/range | 4.6x | 0.8x | 0.8x | 46x |

### End to end, JSON bytes to JSON bytes (median per evaluation)

| case | jsonata2rust (Document) | jsonata2rust (serde_json) | jsonata-core | Java port | jsonata2js | reference jsonata (JS) |
|---|---|---|---|---|---|---|
| family/analytical | 38.6 us | 98.3 us | 232 us | 59.1 us | 53.3 us | 768 us |
| family/analytical-reduced | 36.6 us | 114 us | 232 us | 48.1 us | 53.0 us | 997 us |
| orders/field | 109 us | 364 us | 373 us | 229 us | 184 us | 192 us |
| orders/path | 260 us | 664 us | 675 us | 271 us | 223 us | 374 us |
| orders/predicate | 284 us | 578 us | 674 us | 247 us | 219 us | 1.11 ms |
| orders/aggregate | 351 us | 443 us | 720 us | 230 us | 202 us | 1.90 ms |
| orders/map-filter | 469 us | 423 us | 1.15 ms | 216 us | 209 us | 1.56 ms |
| orders/sort | 511 us | 441 us | 1.08 ms | 257 us | 266 us | 5.70 ms |
| hof/map-sum | 903 us | 3.19 ms | 3.57 ms | 1.60 ms | 1.34 ms | 9.88 ms |
| hof/filter-count | 949 us | 3.09 ms | 3.47 ms | 1.71 ms | 1.51 ms | 11.08 ms |
| hof/reduce | 391 us | 639 us | 2.65 ms | 552 us | 152 us | 12.55 ms |
| hof/tail-recursion | 165 us | 402 us | 1.09 ms | 245 us | 238 us | 4.05 ms |
| hof/sort-fn | 1.07 ms | 1.63 ms | 20.82 ms | 681 us | 1.07 ms | 151 ms |
| string/build | 944 us | 2.99 ms | 4.53 ms | 1.75 ms | 1.38 ms | 8.51 ms |
| string/split | 1.51 ms | 3.55 ms | 9.24 ms | 2.00 ms | 2.44 ms | 13.61 ms |
| string/contains | 915 us | 2.87 ms | 3.57 ms | 1.59 ms | 1.59 ms | 6.50 ms |
| string/length | 848 us | 2.97 ms | 2.78 ms | 1.47 ms | 1.29 ms | 2.38 ms |
| regex/test | 1.07 ms | 3.29 ms | 4.29 ms | 1.72 ms | 1.35 ms | 8.41 ms |
| regex/replace | 8.73 ms | 10.31 ms | 12.24 ms | 7.41 ms | 9.46 ms | 26.58 ms |
| regex/match | 3.60 ms | 5.57 ms | 15.60 ms | 4.42 ms | 2.21 ms | 14.16 ms |
| group/sum | 1.11 ms | 3.20 ms | 2.96 ms | 2.03 ms | 1.55 ms | 4.01 ms |
| group/nested | 1.00 ms | 3.26 ms | 2.98 ms | 2.81 ms | 1.45 ms | 6.18 ms |
| sort/multi | 1.37 ms | 3.49 ms | 4.14 ms | 2.09 ms | 2.40 ms | 59.66 ms |
| sort/desc | 1.08 ms | 3.10 ms | 3.04 ms | 2.04 ms | 1.65 ms | 44.74 ms |
| transform/update | 1.67 ms | 4.13 ms | 69.14 ms | 1.83 ms | 5.37 ms | 14.28 ms |
| large/sum | 796 us | 2.79 ms | 2.68 ms | 1.60 ms | 1.59 ms | 1.99 ms |
| large/filter | 858 us | 2.93 ms | 2.84 ms | 1.48 ms | 1.37 ms | 7.56 ms |
| large/projection | 1.16 ms | 3.29 ms | 4.07 ms | 1.90 ms | 2.73 ms | 12.16 ms |
| large/index | 801 us | 3.13 ms | 2.61 ms | 1.51 ms | 1.32 ms | 1.20 ms |
| large/numbers | 362 us | 673 us | 1.16 ms | 512 us | 252 us | 13.12 ms |
| large/range | 391 us | 670 us | 1.68 ms | 666 us | 307 us | 14.87 ms |


## Results (2026-11-14 run, without jsonata2rust): Evaluation only (median per evaluation; pre-parsed input where the implementation has one)

| case | jsonata-core | jsonata | Java port | jsonata2js | reference jsonata (JS) |
|---|---|---|---|---|---|
| family/analytical | 161 us | excl. | 12.3 us | 17.7 us | 760 us |
| family/analytical-reduced | 296 us | 460 us | 10.5 us | 21.9 us | 937 us |
| orders/field | 719 ns | 15.8 us | 37 ns | 5.1 us | 2.7 us |
| orders/path | 103 us | 88.1 us | 19.7 us | 18.0 us | 206 us |
| orders/predicate | 269 us | 704 us | 31.3 us | 34.6 us | 1.15 ms |
| orders/aggregate | 321 us | 1.15 ms | 30.7 us | 39.3 us | 1.80 ms |
| orders/map-filter | 961 us | excl. | 19.2 us | 25.2 us | 1.62 ms |
| orders/sort | 815 us | excl. | 50.1 us | 80.3 us | 5.79 ms |
| hof/map-sum | 2.63 ms | excl. | 77.8 us | 133 us | 8.40 ms |
| hof/filter-count | 3.13 ms | 13.55 ms | 65.7 us | 128 us | 9.98 ms |
| hof/reduce | 3.48 ms | excl. | 231 us | 47.7 us | 13.64 ms |
| hof/tail-recursion | 1.10 ms | 4.39 ms | 34.8 us | 39.6 us | 4.71 ms |
| hof/sort-fn | 35.33 ms | excl. | 334 us | 1.03 ms | 170 ms |
| string/build | 2.69 ms | excl. | 188 us | 149 us | 7.85 ms |
| string/split | 11.60 ms | excl. | 649 us | 1.24 ms | 11.91 ms |
| string/contains | 1.23 ms | excl. | 81.1 us | 350 us | 5.19 ms |
| string/length | 174 us | excl. | 92.7 us | 88.9 us | 812 us |
| regex/test | 1.61 ms | excl. | 660 us | 174 us | 7.57 ms |
| regex/replace | 11.75 ms | excl. | 12.13 ms | 7.40 ms | 30.21 ms |
| regex/match | 10.89 ms | excl. | 4.05 ms | 885 us | 14.71 ms |
| group/sum | 499 us | 3.41 ms | 189 us | 126 us | 4.30 ms |
| group/nested | 513 us | 17.63 ms | 197 us | 133 us | 5.99 ms |
| sort/multi | 1.79 ms | excl. | 655 us | 990 us | 68.72 ms |
| sort/desc | 560 us | excl. | 533 us | 374 us | 72.56 ms |
| transform/update | 69.56 ms | excl. | 1.02 ms | 4.14 ms | 12.74 ms |
| large/sum | 109 us | 226 us | 26.5 us | 57.2 us | 701 us |
| large/filter | 303 us | 2.43 ms | 85.8 us | 113 us | 9.73 ms |
| large/projection | 1.35 ms | 8.08 ms | 226 us | 755 us | 11.33 ms |
| large/index | 874 ns | 19.8 us | 125 ns | 133 us | 5.5 us |
| large/numbers | 2.08 ms | 9.01 ms | 251 us | 186 us | 14.13 ms |
| large/range | 3.40 ms | excl. | 375 us | 233 us | 12.85 ms |

## Results: End to end, JSON bytes to JSON bytes (median per evaluation)

| case | jsonata-core | jsonata | Java port | jsonata2js | reference jsonata (JS) |
|---|---|---|---|---|---|
| family/analytical | 461 us | excl. | 58.4 us | 55.4 us | 799 us |
| family/analytical-reduced | 379 us | 1.03 ms | 49.3 us | 56.2 us | 1.12 ms |
| orders/field | 612 us | 3.95 ms | 202 us | 208 us | 202 us |
| orders/path | 945 us | 4.20 ms | 228 us | 224 us | 444 us |
| orders/predicate | 902 us | 6.91 ms | 224 us | 215 us | 1.38 ms |
| orders/aggregate | 1.56 ms | 6.82 ms | 211 us | 206 us | 1.96 ms |
| orders/map-filter | 2.18 ms | excl. | 209 us | 202 us | 1.89 ms |
| orders/sort | 1.66 ms | excl. | 230 us | 262 us | 6.31 ms |
| hof/map-sum | 5.51 ms | excl. | 1.55 ms | 1.41 ms | 9.97 ms |
| hof/filter-count | 11.96 ms | 108 ms | 1.72 ms | 1.69 ms | 12.19 ms |
| hof/reduce | 5.68 ms | excl. | 567 us | 160 us | 14.54 ms |
| hof/tail-recursion | 2.37 ms | 5.96 ms | 219 us | 213 us | 5.15 ms |
| hof/sort-fn | 45.59 ms | excl. | 621 us | 1.06 ms | 169 ms |
| string/build | 10.30 ms | excl. | 3.60 ms | 1.44 ms | 10.18 ms |
| string/split | 18.33 ms | excl. | 3.71 ms | 2.50 ms | 15.23 ms |
| string/contains | 3.48 ms | excl. | 2.51 ms | 1.49 ms | 7.49 ms |
| string/length | 2.77 ms | excl. | 2.54 ms | 1.28 ms | 2.49 ms |
| regex/test | 4.16 ms | excl. | 2.66 ms | 1.43 ms | 9.62 ms |
| regex/replace | 15.20 ms | excl. | 12.55 ms | 9.23 ms | 33.81 ms |
| regex/match | 12.09 ms | excl. | 6.92 ms | 2.21 ms | 26.74 ms |
| group/sum | 3.40 ms | 41.29 ms | 2.83 ms | 1.58 ms | 6.67 ms |
| group/nested | 3.31 ms | 44.71 ms | 2.93 ms | 1.46 ms | 8.91 ms |
| sort/multi | 4.62 ms | excl. | 2.97 ms | 2.58 ms | 99.37 ms |
| sort/desc | 3.40 ms | excl. | 2.94 ms | 1.52 ms | 66.68 ms |
| transform/update | 79.80 ms | excl. | 4.42 ms | 5.41 ms | 19.00 ms |
| large/sum | 2.94 ms | 64.15 ms | 2.58 ms | 1.33 ms | 2.55 ms |
| large/filter | 3.02 ms | 60.70 ms | 3.08 ms | 1.36 ms | 8.73 ms |
| large/projection | 4.31 ms | 46.38 ms | 2.97 ms | 2.53 ms | 12.70 ms |
| large/index | 3.21 ms | 57.91 ms | 2.58 ms | 1.36 ms | 1.57 ms |
| large/numbers | 1.30 ms | 661 ms | 929 us | 238 us | 14.98 ms |
| large/range | 1.77 ms | excl. | 780 us | 335 us | 15.20 ms |

## Results: Compile time (median) and ingest / serialise (Rust crates)

| case | jsonata-core compile | jsonata compile | jsonata-core ingest | jsonata-core serialise |
|---|---|---|---|---|
| family/analytical | 369 us | - | 70.7 us | 3.9 us |
| family/analytical-reduced | 377 us | 346 us | 70.6 us | 2.8 us |
| orders/field | 3.7 us | 2.6 us | 516 us | 87 ns |
| orders/path | 3.9 us | 1.5 us | 532 us | 11.4 us |
| orders/predicate | 7.1 us | 4.0 us | 692 us | 6.4 us |
| orders/aggregate | 14.0 us | 2.6 us | 955 us | 105 ns |
| orders/map-filter | 10.0 us | - | 1.05 ms | 3.8 us |
| orders/sort | 14.8 us | - | 1.13 ms | 100 ns |
| hof/map-sum | 8.9 us | - | 4.23 ms | 131 ns |
| hof/filter-count | 22.7 us | 14.6 us | 8.09 ms | 149 ns |
| hof/reduce | 6.0 us | - | 719 us | 178 ns |
| hof/tail-recursion | 12.0 us | 9.8 us | 656 us | 110 ns |
| hof/sort-fn | 5.7 us | - | 566 us | 81 ns |
| string/build | 9.8 us | - | 4.96 ms | 4.6 us |
| string/split | 8.0 us | - | 5.07 ms | 81 ns |
| string/contains | 6.1 us | - | 2.71 ms | 57 ns |
| string/length | 2.5 us | - | 2.57 ms | 52 ns |
| regex/test | 3.5 us | - | 2.66 ms | 66 ns |
| regex/replace | 4.7 us | - | 4.33 ms | 63 ns |
| regex/match | 4.6 us | - | 2.60 ms | 53 ns |
| group/sum | 2.7 us | 1.3 us | 2.81 ms | 212 ns |
| group/nested | 4.3 us | 2.4 us | 2.98 ms | 578 ns |
| sort/multi | 5.1 us | - | 2.88 ms | 160 ns |
| sort/desc | 5.3 us | - | 2.76 ms | 52 ns |
| transform/update | 6.2 us | - | 2.67 ms | 133 ns |
| large/sum | 4.5 us | 1.1 us | 2.77 ms | 60 ns |
| large/filter | 5.9 us | 2.0 us | 3.00 ms | 54 ns |
| large/projection | 5.8 us | 1.9 us | 2.68 ms | 205 us |
| large/index | 3.6 us | 2.7 us | 2.84 ms | 75 ns |
| large/numbers | 4.5 us | 6.2 us | 369 us | 86 ns |
| large/range | 3.0 us | - | 338 us | 54 ns |

## Results: Speed relative to jsonata-core, evaluation only (>1x = the other implementation is slower)

| case | jsonata | Java port | jsonata2js | reference jsonata (JS) |
|---|---|---|---|---|
| family/analytical | - | 0.1x | 0.1x | 4.7x |
| family/analytical-reduced | 1.6x | 0.0x | 0.1x | 3.2x |
| orders/field | 22x | 0.1x | 7.1x | 3.7x |
| orders/path | 0.9x | 0.2x | 0.2x | 2.0x |
| orders/predicate | 2.6x | 0.1x | 0.1x | 4.3x |
| orders/aggregate | 3.6x | 0.1x | 0.1x | 5.6x |
| orders/map-filter | - | 0.0x | 0.0x | 1.7x |
| orders/sort | - | 0.1x | 0.1x | 7.1x |
| hof/map-sum | - | 0.0x | 0.1x | 3.2x |
| hof/filter-count | 4.3x | 0.0x | 0.0x | 3.2x |
| hof/reduce | - | 0.1x | 0.0x | 3.9x |
| hof/tail-recursion | 4.0x | 0.0x | 0.0x | 4.3x |
| hof/sort-fn | - | 0.0x | 0.0x | 4.8x |
| string/build | - | 0.1x | 0.1x | 2.9x |
| string/split | - | 0.1x | 0.1x | 1.0x |
| string/contains | - | 0.1x | 0.3x | 4.2x |
| string/length | - | 0.5x | 0.5x | 4.7x |
| regex/test | - | 0.4x | 0.1x | 4.7x |
| regex/replace | - | 1.0x | 0.6x | 2.6x |
| regex/match | - | 0.4x | 0.1x | 1.4x |
| group/sum | 6.8x | 0.4x | 0.3x | 8.6x |
| group/nested | 34x | 0.4x | 0.3x | 12x |
| sort/multi | - | 0.4x | 0.6x | 38x |
| sort/desc | - | 1.0x | 0.7x | 130x |
| transform/update | - | 0.0x | 0.1x | 0.2x |
| large/sum | 2.1x | 0.2x | 0.5x | 6.4x |
| large/filter | 8.0x | 0.3x | 0.4x | 32x |
| large/projection | 6.0x | 0.2x | 0.6x | 8.4x |
| large/index | 23x | 0.1x | 152x | 6.3x |
| large/numbers | 4.3x | 0.1x | 0.1x | 6.8x |
| large/range | - | 0.1x | 0.1x | 3.8x |

## Results: Heap probe (counting allocator): bytes live after compile / added by ingested input / peak during compile+ingest+evaluate+serialise

| case | subject | compile retained | input retained | peak |
|---|---|---|---|---|
| family/analytical | jsonata-core | 73.2 KiB | 36.0 KiB | 145.1 KiB |
| family/analytical-reduced | jsonata-core | 81.0 KiB | 36.0 KiB | 157.7 KiB |
| family/analytical-reduced | jsonata | 244.6 KiB | n/a | 1.32 MiB |
| orders/field | jsonata-core | 635 B | 323.9 KiB | 568.5 KiB |
| orders/field | jsonata | 1.0 KiB | n/a | 3.47 MiB |
| orders/path | jsonata-core | 732 B | 323.9 KiB | 568.6 KiB |
| orders/path | jsonata | 748 B | n/a | 3.47 MiB |
| orders/predicate | jsonata-core | 1.1 KiB | 323.9 KiB | 569.0 KiB |
| orders/predicate | jsonata | 1.5 KiB | n/a | 3.47 MiB |
| orders/aggregate | jsonata-core | 1.4 KiB | 323.9 KiB | 569.2 KiB |
| orders/aggregate | jsonata | 2.8 KiB | n/a | 4.43 MiB |
| orders/map-filter | jsonata-core | 1.4 KiB | 323.9 KiB | 569.3 KiB |
| orders/sort | jsonata-core | 1.3 KiB | 323.9 KiB | 569.1 KiB |
| hof/map-sum | jsonata-core | 1.3 KiB | 2.01 MiB | 3.57 MiB |
| hof/filter-count | jsonata-core | 1.6 KiB | 2.01 MiB | 3.57 MiB |
| hof/filter-count | jsonata | 4.8 KiB | n/a | 32.67 MiB |
| hof/reduce | jsonata-core | 603 B | 390.9 KiB | 860.3 KiB |
| hof/tail-recursion | jsonata-core | 1.2 KiB | 323.9 KiB | 569.1 KiB |
| hof/tail-recursion | jsonata | 5.0 KiB | n/a | 5.79 MiB |
| hof/sort-fn | jsonata-core | 865 B | 390.9 KiB | 1.15 MiB |
| string/build | jsonata-core | 2.1 KiB | 2.01 MiB | 3.57 MiB |
| string/split | jsonata-core | 1.1 KiB | 2.01 MiB | 3.57 MiB |
| string/contains | jsonata-core | 664 B | 2.01 MiB | 3.57 MiB |
| string/length | jsonata-core | 564 B | 2.01 MiB | 3.57 MiB |
| regex/test | jsonata-core | 668 B | 2.01 MiB | 3.57 MiB |
| regex/replace | jsonata-core | 1.2 KiB | 2.01 MiB | 3.57 MiB |
| regex/match | jsonata-core | 1.1 KiB | 2.01 MiB | 3.57 MiB |
| group/sum | jsonata-core | 805 B | 2.01 MiB | 3.57 MiB |
| group/sum | jsonata | 2.6 KiB | n/a | 34.26 MiB |
| group/nested | jsonata-core | 1.1 KiB | 2.01 MiB | 3.57 MiB |
| group/nested | jsonata | 4.6 KiB | n/a | 38.17 MiB |
| sort/multi | jsonata-core | 1.4 KiB | 2.01 MiB | 3.57 MiB |
| sort/desc | jsonata-core | 567 B | 2.01 MiB | 3.57 MiB |
| transform/update | jsonata-core | 1.8 KiB | 2.01 MiB | 4.63 MiB |
| large/sum | jsonata-core | 429 B | 2.01 MiB | 3.57 MiB |
| large/sum | jsonata | 1.5 KiB | n/a | 30.78 MiB |
| large/filter | jsonata-core | 1.1 KiB | 2.01 MiB | 3.57 MiB |
| large/filter | jsonata | 2.6 KiB | n/a | 32.40 MiB |
| large/projection | jsonata-core | 1.3 KiB | 2.01 MiB | 3.57 MiB |
| large/projection | jsonata | 2.8 KiB | n/a | 32.99 MiB |
| large/index | jsonata-core | 1.1 KiB | 2.01 MiB | 3.57 MiB |
| large/index | jsonata | 2.6 KiB | n/a | 30.78 MiB |
| large/numbers | jsonata-core | 1.2 KiB | 390.9 KiB | 861.0 KiB |
| large/numbers | jsonata | 4.5 KiB | n/a | 397.58 MiB |
| large/range | jsonata-core | 680 B | 390.9 KiB | 1.53 MiB |

## Results: Excluded cases (the implementation cannot run the case or gives a different answer)

- jsonata / family/analytical: error: T1006 @ 313: Attempted to invoke a non-function
- jsonata / orders/map-filter: error: T1006 @ 0: Attempted to invoke a non-function
- jsonata / orders/sort: panic: not implemented: Sorts not yet implemented
- jsonata / hof/map-sum: error: T1006 @ 5: Attempted to invoke a non-function
- jsonata / hof/reduce: error: T1006 @ 0: Attempted to invoke a non-function
- jsonata / hof/sort-fn: error: T1006 @ 0: Attempted to invoke a non-function
- jsonata / string/build: error: T1006 @ 6: Attempted to invoke a non-function
- jsonata / string/split: error: T1006 @ 5: Attempted to invoke a non-function
- jsonata / string/contains: error: T1006 @ 13: Attempted to invoke a non-function
- jsonata / string/length: error: T1006 @ 8: Attempted to invoke a non-function
- jsonata / regex/test: error: S0211 @ 29: The symbol `/` cannot be used as a unary operator
- jsonata / regex/replace: error: S0211 @ 58: The symbol `/` cannot be used as a unary operator
- jsonata / regex/match: error: S0211 @ 54: The symbol `/` cannot be used as a unary operator
- jsonata / sort/multi: panic: not implemented: Sorts not yet implemented
- jsonata / sort/desc: panic: not implemented: Sorts not yet implemented
- jsonata / transform/update: panic: not implemented: TODO: node kind not yet supported: Transform {
    pattern: Ast {
        kind: Path(
            [
                Ast {
                    kind: Name(
                        "items",
                    ),
                    char_index: 7,
                    keep_array: false,
                    cons_array: false,
                    keep_singleton_array: false,
                    group_by: None,
                    predicates: None,
                    stages: None,
                },
            ],
        ),
        char_index: 7,
        keep_array: false,
        cons_array: false,
        keep_singleton_array: false,
        group_by: None,
        predicates: None,
        stages: None,
    },
    update: Ast {
        kind: Unary(
            ObjectConstructor(
                [
                    (
                        Ast {
                            kind: String(
                                "total",
                            ),
                            char_index: 14,
                            keep_array: false,
                            cons_array: false,
                            keep_singleton_array: false,
                            group_by: None,
                            predicates: None,
                            stages: None,
                        },
                        Ast {
                            kind: Binary(
                                Multiply,
                                Ast {
                                    kind: Path(
                                        [
                                            Ast {
                                                kind: Name(
                                                    "price",
                                                ),
                                                char_index: 23,
                                                keep_array: false,
                                                cons_array: false,
                                                keep_singleton_array: false,
                                                group_by: None,
                                                predicates: None,
                                                stages: None,
                                            },
                                        ],
                                    ),
                                    char_index: 23,
                                    keep_array: false,
                                    cons_array: false,
                                    keep_singleton_array: false,
                                    group_by: None,
                                    predicates: None,
                                    stages: None,
                                },
                                Ast {
                                    kind: Path(
                                        [
                                            Ast {
                                                kind: Name(
                                                    "qty",
                                                ),
                                                char_index: 31,
                                                keep_array: false,
                                                cons_array: false,
                                                keep_singleton_array: false,
                                                group_by: None,
                                                predicates: None,
                                                stages: None,
                                            },
                                        ],
                                    ),
                                    char_index: 31,
                                    keep_array: false,
                                    cons_array: false,
                                    keep_singleton_array: false,
                                    group_by: None,
                                    predicates: None,
                                    stages: None,
                                },
                            ),
                            char_index: 29,
                            keep_array: false,
                            cons_array: false,
                            keep_singleton_array: false,
                            group_by: None,
                            predicates: None,
                            stages: None,
                        },
                    ),
                ],
            ),
        ),
        char_index: 13,
        keep_array: false,
        cons_array: false,
        keep_singleton_array: false,
        group_by: None,
        predicates: None,
        stages: None,
    },
    delete: None,
}
- jsonata / large/range: error: T1006 @ 5: Attempted to invoke a non-function


## Java port, re-run 2026-12-21 (final tree)

Replaces the Java columns of "Update 2026-12-19" below, which were measured on the tree before the hardening passes.
Raw: `benches/results/2026-12-21/vs-java.md`, `java_port.json`, `java_port.log`, `java-runs/`.

**Method** (the same as 2026-12-19, so the numbers are comparable). Java: the same jar,
`jsonata-jvm-compiler-1.0.7-SNAPSHOT.jar` (not rebuilt: no file under the Java project's `src` is newer than it), OpenJDK
21.0.10, `-Xms512m -Xmx2g`, default GC, `benches/ports/java/PortBench.java` on the same 31 cases and fixtures with the
same-answer check against `fixtures/expected` (all 31 matched in every run); per case and mode a 1 s warm-up in the same
JVM (no separate warm-up process), then 15 samples of about 50 ms; the statistic is the median of the samples (the minimum
is recorded too). jsonata2rust: `examples/ratio.rs --no-core --both`, `J2R_MS=500`, closures and closures + Cranelift
interleaved in 10 ms batches, 500 ms per implementation and case, best batch, same-answer check of the two first. The
2026-12-19 figures for ours came from the three-way `--both` run with `jsonata-core` interleaved as a third column;
`--no-core` drops that column only (it was not in the Java comparison). Machine quiet (podman machine stopped, nothing
else started); one run = one Java JVM followed by one `ratio` process; **three runs**, every figure below is the
median of the three runs. Ratios are Java time / ours (above 1 = jsonata2rust is faster), evaluation only, `Document`
input / Jackson `JsonNode`.

| case | Java 1.0.7 | jsonata2rust | + Cranelift | Java / ours | Java / ours+C | 2026-12-19: Java / ours, ours+C | Java spread (3 runs, max/min) |
|---|---|---|---|---|---|---|---|
| family/analytical | 9.5 us | 15.1 us | 13.0 us | 0.63x | 0.73x | 0.93x, 1.04x | 1.17 |
| family/analytical-reduced | 10.7 us | 13.4 us | 11.3 us | 0.79x | 0.95x | 0.92x, 1.04x | 1.18 |
| orders/field | 48 ns | 107 ns | 106 ns | 0.45x | 0.46x | 0.40x, 0.39x | 1.12 |
| orders/path | 15.7 us | 6.1 us | 6.1 us | 2.56x | 2.56x | 1.23x, 1.23x | 1.49 |
| orders/predicate | 37.8 us | 17.0 us | 17.7 us | 2.23x | 2.14x | 1.41x, 1.39x | 1.46 |
| orders/aggregate | 33.7 us | 21.4 us | 4.5 us | 1.57x | 7.50x | 1.24x, 6.79x | 1.23 |
| orders/map-filter | 16.6 us | 27.4 us | 27.3 us | 0.61x | 0.61x | 0.65x, 0.65x | 1.11 |
| orders/sort | 46.7 us | 19.7 us | 20.4 us | 2.38x | 2.29x | 2.34x, 2.37x | 1.26 |
| hof/map-sum | 86.2 us | 67.6 us | 15.4 us | 1.27x | 5.60x | 1.32x, 5.80x | 1.39 |
| hof/filter-count | 71.1 us | 74.8 us | 10.1 us | 0.95x | 7.02x | 0.82x, 6.01x | 1.21 |
| hof/reduce | 519.1 us | 224.0 us | 28.6 us | 2.32x | 18.18x | 2.43x, 18.75x | 1.06 |
| hof/tail-recursion | 42.2 us | 56.8 us | 55.4 us | 0.74x | 0.76x | 0.68x, 0.68x | 1.15 |
| hof/sort-fn | 3.60 ms | 766.8 us | 768.7 us | 4.69x | 4.68x | 4.82x, 4.75x | 1.89 |
| string/build | 98.1 us | 104.0 us | 104.0 us | 0.94x | 0.94x | 0.71x, 0.72x | 1.11 |
| string/split | 621.5 us | 582.1 us | 583.8 us | 1.07x | 1.06x | 1.74x, 1.72x | 1.28 |
| string/contains | 60.3 us | 126.4 us | 126.4 us | 0.48x | 0.48x | 0.43x, 0.43x | 1.26 |
| string/length | 65.9 us | 30.7 us | 30.8 us | 2.15x | 2.14x | 0.95x, 0.95x | 1.32 |
| regex/test | 366.4 us | 167.0 us | 168.5 us | 2.19x | 2.17x | 2.06x, 2.17x | 1.06 |
| regex/replace | 4.78 ms | 3.70 ms | 3.86 ms | 1.29x | 1.24x | 1.36x, 1.36x | 1.04 |
| regex/match | 2.05 ms | 1.66 ms | 1.66 ms | 1.23x | 1.24x | 1.44x, 1.45x | 1.23 |
| group/sum | 148.8 us | 34.6 us | 34.3 us | 4.30x | 4.34x | 3.41x, 3.43x | 1.61 |
| group/nested | 124.4 us | 36.4 us | 36.3 us | 3.41x | 3.43x | 3.44x, 3.49x | 1.09 |
| sort/multi | 612.2 us | 197.6 us | 198.7 us | 3.10x | 3.08x | 3.22x, 3.27x | 1.10 |
| sort/desc | 338.1 us | 49.3 us | 49.3 us | 6.85x | 6.85x | 5.60x, 5.67x | 1.15 |
| transform/update | 549.7 us | 695.7 us | 696.5 us | 0.79x | 0.79x | 0.75x, 0.72x | 1.20 |
| large/sum | 19.4 us | 15.1 us | 4.2 us | 1.29x | 4.67x | 1.18x, 4.28x | 1.09 |
| large/filter | 56.4 us | 42.4 us | 10.1 us | 1.33x | 5.59x | 1.15x, 4.66x | 1.14 |
| large/projection | 173.2 us | 159.6 us | 159.5 us | 1.09x | 1.09x | 1.64x, 1.64x | 1.08 |
| large/index | 74 ns | 176 ns | 177 ns | 0.42x | 0.42x | 0.41x, 0.41x | 1.22 |
| large/numbers | 220.8 us | 213.3 us | 98.2 us | 1.04x | 2.25x | 1.16x, 2.54x | 1.04 |
| large/range | 221.1 us | 266.0 us | 57.8 us | 0.83x | 3.82x | 0.83x, 3.80x | 1.09 |
| **geometric mean (31 cases)** | | | | **1.37x** | **2.04x** | 1.29x, 1.93x | |

**Reading the table**

* Geometric mean Java / ours **1.37x** with closures, **2.04x** with Cranelift (2026-12-19: 1.29x / 1.93x). Per run:
  1.44x / 2.14x, 1.32x / 1.97x, 1.37x / 2.04x, so the run-to-run spread of the geometric mean (about ±5%) is as large as
  the change against 2026-12-19. With Java's **minimum** sample instead of its median (the like-for-like figure against
  our best batch): **1.08x / 1.61x** (2026-12-19: 1.06x / 1.58x). The summary stays "about equal with closures, ahead
  with Cranelift on numeric loops".
* Faster than Java on **20 of 31** cases with closures (2026-12-19: 19) and **22 of 31** with Cranelift (23); by Java's
  minimum, 16 and 20 of 31.
* **Java is still faster** on: `orders/field` (48 vs 107 ns) and `large/index` (74 vs 176 ns), per-evaluation fixed
  costs; `string/contains` (60 vs 126 us); `orders/map-filter` (16.6 vs 27.4 us); `hof/tail-recursion` (42 vs 57 us);
  `transform/update` (550 vs 696 us); `large/range` with closures only (221 vs 266 us; 3.8x ours with Cranelift);
  marginally `string/build` (98 vs 104 us) and `hof/filter-count` with closures (71 vs 75 us; 7.0x ours with
  Cranelift). And now the **family fixture**: 9.5 vs 15.1 us (13.0 us with Cranelift), reduced 10.7 vs 13.4 us
  (11.3 us). Our family time did not move (15.4 -> 15.1 us); the Java figure did, from 14.3 to 9.5 us with the same jar
  (its minimum: 5.8 to 8.5 us across the three runs; 2026-11-14: 12.3 us). The Java family figure depends on the
  JVM's JIT decisions in the 1 s warm-up and swings by up to 1.5x between sessions; read the family comparison as "Java
  somewhat ahead" rather than as a factor.
* **What changed on our side** (perf-log entries 7 and 8): `orders/path` 14.5 -> 6.1 us (ratio 1.23x -> 2.56x),
  `string/length` 54.9 -> 30.7 us (0.95x -> 2.15x), `orders/predicate` 21.1 -> 17.0 us (1.41x -> 2.23x),
  `string/build` 126 -> 104 us (0.71x -> 0.94x), `orders/aggregate` 24.4 -> 21.4 us. The plain-field step inlined
  into the path loop (entry 7, #45) and the `concat_n` / `$uppercase` changes (#42, #44) account for these.
* **Moves from the Java side** (our time within 6%): `string/split` 1.74x -> 1.07x (Java 1.07 ms -> 622 us),
  `large/projection` 1.64x -> 1.09x (274 -> 173 us). `group/sum` 3.41x -> 4.30x moved on both sides (ours 38.9 ->
  34.6 us, Java 133 -> 149 us with a spread of 1.61).
  Java's per-case spread across the three runs is 1.04 to 1.89 (median 1.17), ours 1.01 to 1.23 (mostly under 1.06):
  a ratio that moved by less than about 20% has not changed.

Reproduce (PowerShell; each run is one Java JVM then one `ratio` process, three times):

    $env:CARGO_BUILD_JOBS = "2"; cargo build --release --features cranelift --example ratio
    powershell -ExecutionPolicy Bypass -File scripts\run_baselines.ps1 -Skip js,rust,conformance   # Java port, -> java_port.json
    $env:J2R_MS = "500"; $env:J2R_RATIO_OUT = "ours.json"; target\release\examples\ratio.exe --no-core --both
    # rename the outputs of run N to java_port.runN.json / ours.runN.json in one folder, then:
    node benches\results\2026-12-21\java-runs\analyze.js <runs dir> benches\results\2026-12-19\java_port.json benches\results\2026-12-19\ratio\final-500ms.json <out dir>


## Run 2026-12-21, after the single-pass path kernel (perf-log entry 9)

Same laptop, method and harness as "Run 2026-12-21" below (`examples/ratio.rs --both`, `J2R_MS=500`, interleaved
10 ms batches, best batch, same-answer check first), `Document` input, evaluation only, rustc 1.97.1,
`jsonata-core` 2.3.4. The tree has the changes of `perf-log.md`, ninth entry: the single-pass kernel for plain field
paths, a lone field name read directly, the global frame without a per-evaluation names copy, `$contains` with a
string subject answered inline, the inline shape-cache hit for field operands. Raw:
`benches/results/2026-12-21/ratio/final-after-kernel-500ms.json`; the comparison column is the run of perf-log
entry 8 (`final-after-cleanups-500ms.json`, same day). The laptop was slower in absolute terms during this run (the
`jsonata-core` times are 39% higher than in that run, geometric mean), so compare ratios; the effect of the code changes alone
was measured in one binary against the previous tree (perf-log, ninth entry: geometric mean 0.887x of the previous
time with closures, 0.898x with Cranelift, no case slower by more than 2%).

| case | jsonata2rust | + Cranelift | jsonata-core 2.3.4 | core / ours | core / ours+C | entry 8 run: core / ours, ours+C |
|---|---|---|---|---|---|---|
| family/analytical | 19.1 us | 15.6 us | 198.0 us | 10.4x | 12.7x | 9.6x, 11.2x |
| family/analytical-reduced | 17.5 us | 17.2 us | 233.7 us | 13.3x | 13.6x | 11.2x, 13.3x |
| orders/field | 110 ns | 110 ns | 608 ns | 5.6x | 5.5x | 4.2x, 4.2x |
| orders/path | 7.08 us | 7.03 us | 37.0 us | 5.2x | 5.3x | 4.4x, 4.4x |
| orders/predicate | 15.2 us | 14.9 us | 140.2 us | 9.2x | 9.4x | 6.1x, 5.8x |
| orders/aggregate | 27.6 us | 6.22 us | 173.0 us | 6.3x | 27.8x | 5.9x, 28.1x |
| orders/map-filter | 36.7 us | 37.1 us | 611.3 us | 16.7x | 16.5x | 16.4x, 16.5x |
| orders/sort | 26.4 us | 25.8 us | 170.7 us | 6.5x | 6.6x | 6.5x, 6.6x |
| hof/map-sum | 83.4 us | 21.2 us | 897.3 us | 10.8x | 42.4x | 10.1x, 44.1x |
| hof/filter-count | 95.5 us | 13.3 us | 1.14 ms | 11.9x | 85.6x | 11.5x, 82.8x |
| hof/reduce | 273.5 us | 39.1 us | 1.96 ms | 7.2x | 50.2x | 6.9x, 52.4x |
| hof/tail-recursion | 74.5 us | 76.8 us | 882.5 us | 11.8x | 11.5x | 10.6x, 10.7x |
| hof/sort-fn | 1.15 ms | 1.38 ms | 52.26 ms | 45.5x | 38.0x | 30.3x, 34.8x |
| string/build | 136.4 us | 139.4 us | 2.10 ms | 15.4x | 15.1x | 14.4x, 14.4x |
| string/split | 726.9 us | 736.1 us | 7.53 ms | 10.4x | 10.2x | 9.2x, 9.1x |
| string/contains | 92.7 us | 90.1 us | 990.8 us | 10.7x | 11.0x | 5.8x, 5.8x |
| string/length | 33.2 us | 32.5 us | 222.0 us | 6.7x | 6.8x | 5.5x, 5.5x |
| regex/test | 143.4 us | 151.2 us | 1.70 ms | 11.9x | 11.3x | 7.1x, 7.2x |
| regex/replace | 4.76 ms | 4.58 ms | 11.69 ms | 2.5x | 2.6x | 2.7x, 2.7x |
| regex/match | 2.19 ms | 2.19 ms | 11.96 ms | 5.5x | 5.5x | 5.4x, 5.6x |
| group/sum | 55.6 us | 44.0 us | 617.6 us | 11.1x | 14.0x | 11.9x, 12.1x |
| group/nested | 42.3 us | 41.8 us | 599.6 us | 14.2x | 14.4x | 12.1x, 12.0x |
| sort/multi | 288.1 us | 284.1 us | 2.26 ms | 7.8x | 7.9x | 7.8x, 7.2x |
| sort/desc | 68.4 us | 66.8 us | 581.5 us | 8.5x | 8.7x | 8.6x, 8.6x |
| transform/update | 990.2 us | 974.6 us | 11.87 ms | 12.0x | 12.2x | 12.1x, 12.3x |
| large/sum | 17.0 us | 5.62 us | 86.1 us | 5.0x | 15.3x | 3.7x, 14.9x |
| large/filter | 55.3 us | 13.5 us | 311.6 us | 5.6x | 23.2x | 5.3x, 23.0x |
| large/projection | 173.4 us | 167.7 us | 1.38 ms | 8.0x | 8.2x | 6.4x, 6.4x |
| large/index | 195 ns | 198 ns | 1.08 us | 5.5x | 5.4x | 4.5x, 4.5x |
| large/numbers | 258.8 us | 132.8 us | 968.5 us | 3.7x | 7.3x | 3.5x, 7.7x |
| large/range | 348.0 us | 77.0 us | 2.01 ms | 5.8x | 26.1x | 5.0x, 23.2x |
| **geometric mean (31 cases)** | | | | **8.55x** | **12.52x** | 7.42x, 11.17x |

* Against `jsonata-core` 2.3.4: **8.55x** geometric mean with closures only, **12.52x with Cranelift** (entry 8 run:
  7.42x / 11.17x); the family cases 10.4x / 13.3x with closures and 12.7x / 13.6x with Cranelift. Faster on all 31
  cases (2.5x to 45x with closures, up to 86x with Cranelift).
* Largest moves, matching the same-binary A/B: string/contains 5.8x -> 10.7x, regex/test 7.1x -> 11.9x,
  orders/predicate 6.1x -> 9.2x, orders/field 4.2x -> 5.6x, large/index 4.5x -> 5.5x, large/projection 6.4x -> 8.0x,
  large/sum 3.7x -> 5.0x, orders/path 4.4x -> 5.2x. hof/sort-fn's 45.5x closures vs 38.0x Cranelift is run noise (the
  two are equal in the A/B; that case does not use a kernel).
* Smallest ratios with Cranelift: regex/replace 2.6x, orders/path 5.3x, large/index 5.4x, orders/field 5.5x,
  regex/match 5.5x, orders/sort 6.6x, string/length 6.8x, large/numbers 7.3x, sort/multi 7.9x, large/projection 8.2x,
  sort/desc 8.7x, orders/predicate 9.4x.

Reproduce (bash; in PowerShell set the variables with `$env:` first):

    J2R_MS=500 J2R_RATIO_OUT=benches/results/2026-12-21/ratio/final-after-kernel-500ms.json cargo run --release --features cranelift --example ratio -- --both


## Run 2026-12-21 (after the regression fixes of perf-log entry 7)

Same laptop, method and harness as the 2026-12-20 run below (`examples/ratio.rs --both`, `J2R_MS=500`, interleaved
10 ms batches, best batch, same-answer check first), `Document` input, evaluation only, rustc 1.97.1,
`jsonata-core` 2.3.4. The tree has the changes of `perf-log.md`, seventh entry (the call-path regressions of the
hardening passes removed, a plain-field step inlined into path loops, `$uppercase`/`$lowercase` in the arena). Raw:
`benches/results/2026-12-21/ratio/final-500ms.json`. The laptop was faster in absolute terms than on 2026-12-20
(the `jsonata-core` times are 26% lower, geometric mean), so compare ratios between runs; the per-case effect of the
code changes alone was measured in one binary against the tree before the hardening passes (perf-log, seventh entry).

| case | jsonata2rust | + Cranelift | jsonata-core 2.3.4 | core / ours | core / ours+C | 2026-12-20: core / ours, ours+C |
|---|---|---|---|---|---|---|
| family/analytical | 15.0 us | 13.6 us | 149.5 us | 10.0x | 11.0x | 9.4x, 10.5x |
| family/analytical-reduced | 13.8 us | 12.4 us | 170.2 us | 12.4x | 13.8x | 10.8x, 12.0x |
| orders/field | 109 ns | 107 ns | 443 ns | 4.1x | 4.1x | 3.2x, 3.9x |
| orders/path | 6.17 us | 6.34 us | 27.1 us | 4.4x | 4.3x | 1.8x, 1.8x |
| orders/predicate | 16.7 us | 17.3 us | 102.2 us | 6.1x | 5.9x | 4.6x, 4.6x |
| orders/aggregate | 22.5 us | 4.59 us | 127.0 us | 5.6x | 27.7x | 5.1x, 28.9x |
| orders/map-filter | 28.6 us | 28.6 us | 470.5 us | 16.4x | 16.5x | 15.6x, 15.5x |
| orders/sort | 19.6 us | 19.5 us | 145.3 us | 7.4x | 7.4x | 6.8x, 6.7x |
| hof/map-sum | 65.9 us | 15.4 us | 673.8 us | 10.2x | 43.6x | 10.3x, 42.9x |
| hof/filter-count | 78.3 us | 10.7 us | 888.2 us | 11.3x | 83.1x | 11.0x, 83.1x |
| hof/reduce | 232.6 us | 30.5 us | 1.61 ms | 6.9x | 52.6x | 7.0x, 53.9x |
| hof/tail-recursion | 59.5 us | 58.3 us | 643.2 us | 10.8x | 11.0x | 10.4x, 10.5x |
| hof/sort-fn | 863.1 us | 866.9 us | 19.58 ms | 22.7x | 22.6x | 28.6x, 29.0x |
| string/build | 114.6 us | 113.4 us | 1.62 ms | 14.1x | 14.3x | 10.8x, 11.0x |
| string/split | 640.5 us | 637.9 us | 5.84 ms | 9.1x | 9.2x | 13.6x, 13.7x |
| string/contains | 138.9 us | 139.7 us | 820.0 us | 5.9x | 5.9x | 5.6x, 5.6x |
| string/length | 33.3 us | 33.2 us | 188.7 us | 5.7x | 5.7x | 3.2x, 3.2x |
| regex/test | 189.1 us | 190.4 us | 1.33 ms | 7.0x | 7.0x | 6.8x, 6.8x |
| regex/replace | 3.84 ms | 3.85 ms | 9.19 ms | 2.4x | 2.4x | 2.5x, 2.4x |
| regex/match | 1.87 ms | 1.85 ms | 9.55 ms | 5.1x | 5.2x | 5.1x, 5.1x |
| group/sum | 39.8 us | 39.1 us | 466.8 us | 11.7x | 11.9x | 12.5x, 12.5x |
| group/nested | 40.4 us | 41.6 us | 498.6 us | 12.3x | 12.0x | 12.0x, 12.0x |
| sort/multi | 226.6 us | 223.1 us | 1.66 ms | 7.3x | 7.5x | 7.1x, 7.3x |
| sort/desc | 55.5 us | 54.9 us | 471.2 us | 8.5x | 8.6x | 8.7x, 9.9x |
| transform/update | 775.8 us | 774.6 us | 9.10 ms | 11.7x | 11.7x | 17.2x, 19.6x |
| large/sum | 16.6 us | 4.59 us | 68.3 us | 4.1x | 14.9x | 3.2x, 13.2x |
| large/filter | 48.6 us | 11.0 us | 249.6 us | 5.1x | 22.7x | 5.5x, 23.3x |
| large/projection | 183.2 us | 180.6 us | 1.15 ms | 6.3x | 6.4x | 8.7x, 8.4x |
| large/index | 193 ns | 195 ns | 865 ns | 4.5x | 4.4x | 4.2x, 4.3x |
| large/numbers | 227.7 us | 107.7 us | 818.0 us | 3.6x | 7.6x | 3.6x, 7.9x |
| large/range | 268.5 us | 57.5 us | 1.30 ms | 4.8x | 22.6x | 5.2x, 24.7x |
| **geometric mean (31 cases)** | | | | **7.36x** | **10.96x** | 6.97x, 10.65x |

* Against `jsonata-core` 2.3.4: **7.36x** geometric mean with closures only, **10.96x with Cranelift**; on the two
  family cases 10.0x (9.97x unrounded) / 12.4x (closures) and 11.0x / 13.8x (Cranelift). Faster on all 31 cases
  (2.4x to 22.7x with closures, up to 83.1x with Cranelift).
* Real gains of this tree (same-binary A/B against the tree before the hardening passes, perf-log seventh entry): orders/path 2.4x,
  string/length 1.6x, orders/predicate 1.25x, string/build 1.2x faster. Cases whose ratio fell against 2026-12-20
  (string/split, transform/update, large/projection, hof/sort-fn) did not get slower in that A/B (0.87x to 1.03x
  of the earlier time): the `jsonata-core` side of those cases swings between runs.
* Smallest ratios with Cranelift: regex/replace 2.4x, orders/field 4.1x, orders/path 4.3x, large/index 4.4x,
  regex/match 5.2x, string/length 5.7x, orders/predicate 5.9x, string/contains 5.9x, large/projection 6.4x,
  regex/test 7.0x, orders/sort 7.4x, sort/multi 7.5x, large/numbers 7.6x, sort/desc 8.6x, string/split 9.2x.
* `with_cranelift(true)` changes nothing measurable on orders/path and orders/predicate (no kernel for them; 0.97x).

Reproduce (bash; in PowerShell set the variables with `$env:` first):

    J2R_MS=500 J2R_RATIO_OUT=benches/results/2026-12-21/ratio/final-500ms.json cargo run --release --features cranelift --example ratio -- --both


## Final run 2026-12-20 (after the hardening passes)

The final figures of release 0.1.0: same laptop, method and harness as the 2026-12-19 update below
(`examples/ratio.rs`, interleaved 10 ms batches, 500 ms per implementation and case, best batch, same-answer check
against `jsonata-core` first), `Document` input, evaluation only, rustc 1.97.1, `jsonata-core` 2.3.4. The tree is
the final one, after the seven hardening passes (`perf-log.md`, sixth entry). Raw:
`benches/results/2026-12-20/ratio/final-500ms.json`.

The laptop was about 36% slower in absolute terms than on 2026-12-19 (the `jsonata-core` times moved as much as
ours), so compare the ratio columns between the two runs, not the times. The Java port was not re-measured; its
2026-12-19 comparison (below) was made on the tree before the hardening passes, whose closures-only geometric mean
was 7.06x against 6.97x now.

| case | jsonata2rust | + Cranelift | jsonata-core 2.3.4 | core / ours | core / ours+C | 2026-12-19: core / ours, ours+C |
|---|---|---|---|---|---|---|
| family/analytical | 21.2 us | 18.9 us | 199 us | 9.4x | 10.5x | 9.4x, 10.5x |
| family/analytical-reduced | 19.7 us | 17.7 us | 212 us | 10.8x | 12.0x | 10.6x, 12.0x |
| orders/field | 192 ns | 157 ns | 614 ns | 3.2x | 3.9x | 4.2x, 4.1x |
| orders/path | 20.1 us | 20.2 us | 36.1 us | 1.8x | 1.8x | 1.9x, 1.9x |
| orders/predicate | 29.6 us | 29.7 us | 136 us | 4.6x | 4.6x | 4.8x, 4.8x |
| orders/aggregate | 34.1 us | 6.0 us | 173 us | 5.1x | 28.9x | 5.2x, 28.3x |
| orders/map-filter | 38.7 us | 39.1 us | 604 us | 15.6x | 15.5x | 15.2x, 15.1x |
| orders/sort | 24.7 us | 25.3 us | 169 us | 6.8x | 6.7x | 6.0x, 6.1x |
| hof/map-sum | 91.2 us | 21.8 us | 937 us | 10.3x | 42.9x | 10.0x, 44.2x |
| hof/filter-count | 105 us | 13.8 us | 1.15 ms | 11.0x | 83.1x | 11.7x, 85.6x |
| hof/reduce | 302 us | 39.0 us | 2.10 ms | 7.0x | 53.9x | 6.7x, 51.7x |
| hof/tail-recursion | 75.5 us | 75.0 us | 787 us | 10.4x | 10.5x | 9.3x, 9.2x |
| hof/sort-fn | 1.07 ms | 1.05 ms | 30.53 ms | 28.6x | 29.0x | 21.6x, 21.2x |
| string/build | 194 us | 189 us | 2.08 ms | 10.8x | 11.0x | 12.1x, 12.2x |
| string/split | 848 us | 840 us | 11.52 ms | 13.6x | 13.7x | 9.4x, 9.3x |
| string/contains | 185 us | 183 us | 1.03 ms | 5.6x | 5.6x | 5.8x, 5.9x |
| string/length | 68.8 us | 68.0 us | 217 us | 3.2x | 3.2x | 3.2x, 3.2x |
| regex/test | 244 us | 245 us | 1.66 ms | 6.8x | 6.8x | 6.8x, 7.1x |
| regex/replace | 4.84 ms | 5.03 ms | 11.98 ms | 2.5x | 2.4x | 2.4x, 2.4x |
| regex/match | 2.43 ms | 2.41 ms | 12.27 ms | 5.1x | 5.1x | 5.2x, 5.2x |
| group/sum | 47.5 us | 47.6 us | 595 us | 12.5x | 12.5x | 11.3x, 11.3x |
| group/nested | 50.7 us | 50.7 us | 607 us | 12.0x | 12.0x | 11.4x, 11.5x |
| sort/multi | 297 us | 287 us | 2.10 ms | 7.1x | 7.3x | 7.4x, 7.6x |
| sort/desc | 72.9 us | 63.9 us | 631 us | 8.7x | 9.9x | 7.8x, 7.9x |
| transform/update | 1.08 ms | 945 us | 18.55 ms | 17.2x | 19.6x | 14.7x, 14.0x |
| large/sum | 26.4 us | 6.3 us | 83.3 us | 3.2x | 13.2x | 4.2x, 15.3x |
| large/filter | 57.3 us | 13.6 us | 317 us | 5.5x | 23.3x | 5.7x, 22.8x |
| large/projection | 262 us | 273 us | 2.28 ms | 8.7x | 8.4x | 6.3x, 6.3x |
| large/index | 265 ns | 262 ns | 1.1 us | 4.2x | 4.3x | 14.4x, 14.3x |
| large/numbers | 288 us | 132 us | 1.04 ms | 3.6x | 7.9x | 3.5x, 7.8x |
| large/range | 369 us | 77.5 us | 1.91 ms | 5.2x | 24.7x | 4.9x, 22.2x |
| **geometric mean (31 cases)** | | | | **6.97x** | **10.65x** | 7.06x, 10.55x |

* Against `jsonata-core` 2.3.4: **6.97x** geometric mean with closures only, **10.65x with Cranelift**; on the two
  family cases 9.4x / 10.8x (closures) and 10.5x / 12.0x (Cranelift). Faster on all 31 cases (1.8x to 28.6x with
  closures).
* Smallest ratios with Cranelift: orders/path 1.8x, regex/replace 2.4x, string/length 3.2x, orders/field 3.9x, large/index 4.3x, orders/predicate 4.6x, regex/match 5.1x, string/contains 5.6x, orders/sort 6.7x, regex/test 6.8x, sort/multi 7.3x, large/numbers 7.9x, large/projection 8.4x, sort/desc 9.9x.
* Cranelift helps the numeric loops: hof/filter-count 7.6x, hof/reduce 7.7x, orders/aggregate 5.7x, large/range 4.8x,
  large/filter 4.2x, hof/map-sum 4.2x, large/sum 4.2x, large/numbers 2.2x faster than the closures; elsewhere it is
  within noise.
* Moves against 2026-12-19 are discussed in `perf-log.md` (sixth entry): the geometric means moved within noise;
  the sub-microsecond cases `orders/field` and `large/index` lost ratio (per-call costs, and a large swing of the
  `jsonata-core` side for `large/index`).

Reproduce (bash; in PowerShell `$env:J2R_MS = "500"` first):

    J2R_MS=500 cargo run --release --features cranelift --example ratio -- --both


## Update 2026-12-19: jsonata-core 2.3.4, Cranelift kernels, Java port 1.0.7-SNAPSHOT

> Measured on the tree **before the hardening passes**; kept as history. The jsonata-core and Cranelift figures are superseded by "Run 2026-12-21" and "Final run 2026-12-20" above, the Java comparison by "Java port, re-run 2026-12-21" (same method, three runs: 1.37x / 2.04x instead of 1.29x / 1.93x).

What changed since the tables above: `jsonata-core` re-pinned from 2.2.14 to **2.3.4**; jsonata2rust gained the closure-level passes of
`perf-log.md` (items 32 to 40) and the opt-in **Cranelift kernels** (`CompileOptions::with_cranelift(true)`, feature `cranelift`);
the Java port was **rebuilt from the current checkout** of jsonata-jvm-compiler (`mvn -o package -DskipTests`, jar
`jsonata-jvm-compiler-1.0.7-SNAPSHOT`; the 2026-11-14 run used the stale 1.0.6-SNAPSHOT jar). Same laptop as above, rustc 1.97.1,
OpenJDK 21.0.10 (`-Xms512m -Xmx2g`).

**Method.** jsonata2rust and jsonata-core: `examples/ratio.rs`, which times ours, ours with Cranelift and `jsonata-core` *interleaved* in
10 ms batches for 500 ms per implementation and case and keeps the best batch; it first compares each answer with `jsonata-core`'s.
Raw: `benches/results/2026-12-19/ratio/final-500ms.json`. Java: `benches/ports/java/PortBench.java` on the same fixtures with the same
same-answer check against `fixtures/expected` (all 31 cases matched), median of 15 samples of about 50 ms after a 1 s warm-up (raw:
`benches/results/2026-12-19/java_port.json`). `Document` input / Jackson `JsonNode`; evaluation only.

**Fairness caveat.** The two harnesses differ: jsonata2rust's figure is its *best* batch, Java's is a *median*. Using Java's *minimum*
instead (also recorded in the JSON) lowers the Java ratios: geometric mean 1.06x (closures) and 1.58x (Cranelift) instead of the 1.29x
and 1.93x in the table. Read the Java columns as "about the same speed, ahead on some shapes and behind on others", not as a precise factor.
Java's 1.0.7 figures are also closer to ours than the 2026-11-14 ones were because both sides got faster.

Ratios are the other implementation's time divided by ours (above 1 = jsonata2rust is faster).

| case | jsonata2rust | + Cranelift | jsonata-core 2.3.4 | core / ours | core / ours+C | Java 1.0.7 | Java / ours | Java / ours+C |
|---|---|---|---|---|---|---|---|---|
| family/analytical | 15.4 us | 13.8 us | 144.8 us | 9.4x | 10.5x | 14.3 us | 0.93x | 1.04x |
| family/analytical-reduced | 14.0 us | 12.4 us | 148.3 us | 10.6x | 12.0x | 12.9 us | 0.92x | 1.04x |
| orders/field | 108 ns | 109 ns | 452 ns | 4.2x | 4.1x | 43 ns | 0.40x | 0.39x |
| orders/path | 14.5 us | 14.4 us | 27.3 us | 1.9x | 1.9x | 17.8 us | 1.23x | 1.23x |
| orders/predicate | 21.1 us | 21.4 us | 102.0 us | 4.8x | 4.8x | 29.7 us | 1.41x | 1.39x |
| orders/aggregate | 24.4 us | 4.5 us | 126.6 us | 5.2x | 28.3x | 30.4 us | 1.24x | 6.79x |
| orders/map-filter | 28.0 us | 28.1 us | 425.2 us | 15.2x | 15.1x | 18.2 us | 0.65x | 0.65x |
| orders/sort | 20.6 us | 20.3 us | 124.2 us | 6.0x | 6.1x | 48.1 us | 2.34x | 2.37x |
| hof/map-sum | 67.7 us | 15.3 us | 677.6 us | 10.0x | 44.2x | 89.1 us | 1.32x | 5.80x |
| hof/filter-count | 74.1 us | 10.1 us | 867.3 us | 11.7x | 85.6x | 61.0 us | 0.82x | 6.01x |
| hof/reduce | 220.1 us | 28.5 us | 1.47 ms | 6.7x | 51.7x | 534.0 us | 2.43x | 18.75x |
| hof/tail-recursion | 62.9 us | 63.0 us | 582.1 us | 9.3x | 9.2x | 43.0 us | 0.68x | 0.68x |
| hof/sort-fn | 839.5 us | 852.8 us | 18.10 ms | 21.6x | 21.2x | 4.05 ms | 4.82x | 4.75x |
| string/build | 126.1 us | 125.2 us | 1.53 ms | 12.1x | 12.2x | 89.6 us | 0.71x | 0.72x |
| string/split | 616.5 us | 621.2 us | 5.76 ms | 9.4x | 9.3x | 1.07 ms | 1.74x | 1.72x |
| string/contains | 129.7 us | 129.4 us | 757.2 us | 5.8x | 5.9x | 55.7 us | 0.43x | 0.43x |
| string/length | 54.9 us | 55.2 us | 175.8 us | 3.2x | 3.2x | 52.3 us | 0.95x | 0.95x |
| regex/test | 186.4 us | 177.3 us | 1.26 ms | 6.8x | 7.1x | 384.7 us | 2.06x | 2.17x |
| regex/replace | 3.78 ms | 3.77 ms | 8.89 ms | 2.4x | 2.4x | 5.15 ms | 1.36x | 1.36x |
| regex/match | 1.74 ms | 1.73 ms | 9.06 ms | 5.2x | 5.2x | 2.50 ms | 1.44x | 1.45x |
| group/sum | 38.9 us | 38.7 us | 438.5 us | 11.3x | 11.3x | 132.5 us | 3.41x | 3.43x |
| group/nested | 39.9 us | 39.4 us | 454.7 us | 11.4x | 11.5x | 137.3 us | 3.44x | 3.49x |
| sort/multi | 213.6 us | 210.3 us | 1.59 ms | 7.4x | 7.6x | 687.1 us | 3.22x | 3.27x |
| sort/desc | 55.3 us | 54.6 us | 433.1 us | 7.8x | 7.9x | 309.5 us | 5.60x | 5.67x |
| transform/update | 706.6 us | 741.6 us | 10.39 ms | 14.7x | 14.0x | 532.9 us | 0.75x | 0.72x |
| large/sum | 16.6 us | 4.6 us | 70.1 us | 4.2x | 15.3x | 19.6 us | 1.18x | 4.28x |
| large/filter | 44.6 us | 11.0 us | 252.1 us | 5.7x | 22.8x | 51.4 us | 1.15x | 4.66x |
| large/projection | 166.7 us | 166.7 us | 1.06 ms | 6.3x | 6.3x | 274.0 us | 1.64x | 1.64x |
| large/index | 182 ns | 183 ns | 2.6 us | 14.4x | 14.3x | 74 ns | 0.41x | 0.41x |
| large/numbers | 217.9 us | 99.2 us | 772.3 us | 3.5x | 7.8x | 252.5 us | 1.16x | 2.54x |
| large/range | 255.7 us | 55.9 us | 1.24 ms | 4.9x | 22.2x | 212.3 us | 0.83x | 3.80x |
| **geometric mean (31 cases)** | | | | **7.06x** | **10.55x** | | **1.29x** | **1.93x** |

**Reading the table**

* Against **jsonata-core 2.3.4**: 7.06x geometric mean with closures only, **10.55x with Cranelift**; on the two family cases 9.4x / 10.6x
  (closures) and 10.5x / 12.0x (Cranelift). Smallest ratios with Cranelift: orders/path 1.9x (core needs only 27 us),
  regex/replace 2.4x (time is inside the `regex` crate), string/length 3.2x, orders/field 4.2x, orders/predicate 4.8x, regex/match 5.2x,
  string/contains 5.8x, orders/sort 6.0x, regex/test 6.8x.
* Against the **Java port**: jsonata2rust is faster on 19 of 31 cases with closures and on 23 of 31 with Cranelift (median-based).
  Cranelift matters most on numeric loops: hof/reduce 19x, orders/aggregate 6.8x, hof/filter-count 6.0x, hof/map-sum 5.8x, large/filter 4.7x.
  Java is clearly faster on: orders/field (43 ns vs 108 ns), large/index (74 ns vs 182 ns), string/contains (56 vs 130 us),
  orders/map-filter (18 vs 28 us), hof/tail-recursion (43 vs 63 us), string/build (90 vs 126 us), transform/update (533 vs 707 us),
  and it is level or slightly ahead on family/analytical (14.3 vs 15.4 us; 13.8 us with Cranelift; by minimum 11.9 us).
* Cranelift gains nothing (within noise) on the cases without a numeric loop: paths, sorts, groups, strings, regex, transforms.
  Compile time with the option is much higher (it generates code), measured by `examples/compile_time.rs` (median of 41 compiles):
  `$sum(items.price)` 25 us -> 597 us, `$count(items[price > 50 and qty < 5])` 15 -> 886 us, `$reduce(n, function($a, $b){ $a + $b })` 10 -> 431 us,
  `$sum(Account.Order.Product.(Price * Quantity))` 15 us -> 1.46 ms, the family fixture 1.5 -> 18.5 ms. Break-even against the evaluation time it saves
  is about 2 to 70 evaluations for the loop cases and about 10,000 for the family fixture.

Reproduce:

    cargo build --release --features cranelift --example ratio
    J2R_MS=500 target/release/examples/ratio --both                      # jsonata2rust, + Cranelift, jsonata-core 2.3.4
    powershell -ExecutionPolicy Bypass -File scripts\run_baselines.ps1 -Skip js,rust,conformance   # the Java port (rebuild its jar first)
