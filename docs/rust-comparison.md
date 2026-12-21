# Comparison with the two other Rust JSONata crates

> **Historical page: the 2026-11-16 run against `jsonata-core` 2.2.14**, before the fifth performance pass, the
> Cranelift option and the hardening passes. Current figures against `jsonata-core` 2.3.4 (which passes 1,674 of the
> 1,686 suite cases): [benchmarks.md](benchmarks.md), section "Run 2026-12-21" (31 cases, evaluation only; the
> earlier "Final run 2026-12-20" follows it; `jsonata` 0.0.0 was not re-measured).

jsonata2rust against `jsonata-core` 2.2.14 and `jsonata` 0.0.0 (johanventer/jsonata-rust), 31 cases,
criterion medians, same machine and method as [benchmarks.md](benchmarks.md). Data: the sliced run
`benches/results/2026-11-16-q1..q9`; `jsonata` figures for the slices that skipped it (`*`) come from the
2026-11-14 run. Regenerate: `node scripts/rust_comparison.js docs/rust-comparison.md benches/results/2026-11-16-q{1..9} --fallback benches/results/2026-11-14`.

Conformance on the official suite (1,686 cases) at the time: jsonata2rust **1,686**, `jsonata-core` 2.2.14 1,668, `jsonata` 767.

### Rust implementations, evaluation only (median per evaluation, input already parsed)

| case | jsonata2rust (Document) | jsonata2rust (serde_json) | jsonata-core | jsonata 0.0.0 | jsonata-core / ours | jsonata / ours |
|---|---|---|---|---|---|---|
| family/analytical | 20.7 us | 39.7 us | 181.0 us | excl. | 8.7x | - |
| family/analytical-reduced | 16.9 us | 32.9 us | 171.9 us | 323.2 us | 10x | 19x |
| orders/aggregate | 27.6 us | 70.6 us | 254.8 us | 710.3 us | 9.2x | 26x |
| orders/field | 118 ns | 182 ns | 465 ns | 12.6 us | 3.9x | 107x |
| orders/map-filter | 31.5 us | 59.4 us | 549.8 us | excl. | 17x | - |
| orders/path | 22.8 us | 56.5 us | 81.6 us | 50.5 us | 3.6x | 2.2x |
| orders/predicate | 24.5 us | 62.8 us | 168.6 us | 484.7 us | 6.9x | 20x |
| orders/sort | 57.4 us | 87.4 us | 138.6 us | excl. | 2.4x | - |
| hof/filter-count | 82.7 us | 212.4 us | 976.2 us | 3.71 ms | 12x | 45x |
| hof/map-sum | 70.1 us | 202.6 us | 823.2 us | excl. | 12x | - |
| hof/reduce | 282.0 us | 298.2 us | 1.76 ms | excl. | 6.2x | - |
| hof/sort-fn | 906.6 us | 912.5 us | 21.4 ms | excl. | 24x | - |
| hof/tail-recursion | 66.9 us | 71.1 us | 669.6 us | 2.16 ms | 10x | 32x |
| string/build | 133.6 us | 237.1 us | 1.90 ms | excl. | 14x | - |
| string/contains | 139.7 us | 241.7 us | 1.02 ms | excl. | 7.3x | - |
| string/length | 54.1 us | 126.5 us | 191.3 us | excl. | 3.5x | - |
| string/split | 701.4 us | 752.2 us | 7.06 ms | excl. | 10x | - |
| regex/match | 2.65 ms | 2.76 ms | 10.2 ms | excl. | 3.8x | - |
| regex/replace | 7.07 ms | 9.05 ms | 9.78 ms | excl. | 1.4x | - |
| regex/test | 266.0 us | 372.7 us | 1.60 ms | excl. | 6.0x | - |
| group/nested | 237.6 us | 439.3 us | 468.0 us | 17.6 ms * | 2.0x | 74x |
| group/sum | 153.9 us | 324.0 us | 446.8 us | 3.41 ms * | 2.9x | 22x |
| sort/desc | 197.2 us | 286.8 us | 519.0 us | excl. | 2.6x | - |
| sort/multi | 497.9 us | 654.6 us | 1.79 ms | excl. | 3.6x | - |
| transform/update | 719.0 us | 1.28 ms | 63.5 ms | excl. | 88x | - |
| large/filter | 47.7 us | 164.9 us | 254.6 us | 2.43 ms * | 5.3x | 51x |
| large/index | 204 ns | 289 ns | 876 ns | 19.8 us * | 4.3x | 97x |
| large/numbers | 254.0 us | 276.7 us | 813.3 us | 9.01 ms * | 3.2x | 35x |
| large/projection | 169.4 us | 357.5 us | 1.14 ms | 8.08 ms * | 6.7x | 48x |
| large/range | 281.5 us | 285.0 us | 1.30 ms | excl. | 4.6x | - |
| large/sum | 16.4 us | 61.0 us | 76.5 us | 226.2 us * | 4.7x | 14x |

Geometric mean of the slowdown relative to jsonata2rust (Document): jsonata-core 6.2x over 31 cases; jsonata 0.0.0 30.6x over 14 cases (only cases it can run).

### Rust implementations, end to end (JSON text to JSON text)

| case | jsonata2rust (Document) | jsonata2rust (serde_json) | jsonata-core | jsonata 0.0.0 | jsonata-core / ours | jsonata / ours |
|---|---|---|---|---|---|---|
| family/analytical | 38.6 us | 98.3 us | 231.6 us | excl. | 6.0x | - |
| family/analytical-reduced | 36.6 us | 114.3 us | 231.8 us | 625.7 us | 6.3x | 17x |
| orders/aggregate | 351.3 us | 443.4 us | 720.0 us | 3.71 ms | 2.0x | 11x |
| orders/field | 109.3 us | 363.7 us | 373.0 us | 3.45 ms | 3.4x | 32x |
| orders/map-filter | 469.1 us | 422.9 us | 1.15 ms | excl. | 2.5x | - |
| orders/path | 259.6 us | 663.8 us | 675.4 us | 2.79 ms | 2.6x | 11x |
| orders/predicate | 284.2 us | 578.2 us | 674.1 us | 3.74 ms | 2.4x | 13x |
| orders/sort | 160.9 us | 418.2 us | 508.3 us | excl. | 3.2x | - |
| hof/filter-count | 949.0 us | 3.09 ms | 3.47 ms | 33.2 ms | 3.7x | 35x |
| hof/map-sum | 902.9 us | 3.19 ms | 3.57 ms | excl. | 4.0x | - |
| hof/reduce | 391.1 us | 639.1 us | 2.65 ms | excl. | 6.8x | - |
| hof/sort-fn | 1.01 ms | 1.35 ms | 21.0 ms | excl. | 21x | - |
| hof/tail-recursion | 165.2 us | 401.9 us | 1.09 ms | 7.91 ms | 6.6x | 48x |
| string/build | 943.8 us | 2.99 ms | 4.53 ms | excl. | 4.8x | - |
| string/contains | 915.4 us | 2.87 ms | 3.57 ms | excl. | 3.9x | - |
| string/length | 848.2 us | 2.97 ms | 2.78 ms | excl. | 3.3x | - |
| string/split | 1.51 ms | 3.55 ms | 9.24 ms | excl. | 6.1x | - |
| regex/match | 3.60 ms | 5.57 ms | 15.6 ms | excl. | 4.3x | - |
| regex/replace | 8.73 ms | 10.3 ms | 12.2 ms | excl. | 1.4x | - |
| regex/test | 1.07 ms | 3.29 ms | 4.29 ms | excl. | 4.0x | - |
| group/nested | 1.00 ms | 3.26 ms | 2.98 ms | 44.7 ms * | 3.0x | 45x |
| group/sum | 1.11 ms | 3.20 ms | 2.96 ms | 41.3 ms * | 2.7x | 37x |
| sort/desc | 1.08 ms | 3.10 ms | 3.04 ms | excl. | 2.8x | - |
| sort/multi | 1.37 ms | 3.49 ms | 4.14 ms | excl. | 3.0x | - |
| transform/update | 1.67 ms | 4.13 ms | 69.1 ms | excl. | 41x | - |
| large/filter | 857.5 us | 2.93 ms | 2.84 ms | 60.7 ms * | 3.3x | 71x |
| large/index | 801.2 us | 3.13 ms | 2.61 ms | 57.9 ms * | 3.3x | 72x |
| large/numbers | 361.8 us | 673.1 us | 1.16 ms | 660.6 ms * | 3.2x | 1826x |
| large/projection | 1.16 ms | 3.29 ms | 4.07 ms | 46.4 ms * | 3.5x | 40x |
| large/range | 390.9 us | 669.7 us | 1.68 ms | excl. | 4.3x | - |
| large/sum | 795.6 us | 2.79 ms | 2.68 ms | 64.1 ms * | 3.4x | 81x |

Geometric mean of the slowdown relative to jsonata2rust (Document): jsonata-core 4.1x over 31 cases; jsonata 0.0.0 42.7x over 14 cases (only cases it can run).

`excl.` = the crate cannot run the case or gives another answer (reasons below); `n/a` = not measured. `*` = figure from the fallback run, not the sliced run.

#### Exclusions of `jsonata` 0.0.0

* error: T1006 @ N: Attempted to invoke a non-function: family/analytical, orders/map-filter, hof/map-sum, hof/reduce, hof/sort-fn, string/build, string/split, string/contains, string/length, large/range
* panic: not implemented: Sorts not yet implemented: orders/sort, sort/multi, sort/desc
* error: S0211 @ N: The symbol `/` cannot be used as a unary operator: regex/test, regex/replace, regex/match
* panic: not implemented: TODO: node kind not yet supported: Transform: transform/update
