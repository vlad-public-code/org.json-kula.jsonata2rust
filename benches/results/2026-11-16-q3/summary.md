
### Evaluation only (median per evaluation; pre-parsed input where the implementation has one)

| case | jsonata2rust doc | jsonata2rust serde | jsonata-core | jsonata | Java port | jsonata2js | reference jsonata (JS) |
|---|---|---|---|---|---|---|---|
| family/analytical | - | - | - | - | - | - | - |
| family/analytical-reduced | - | - | - | - | - | - | - |
| orders/field | - | - | - | - | - | - | - |
| orders/path | - | - | - | - | - | - | - |
| orders/predicate | - | - | - | - | - | - | - |
| orders/aggregate | - | - | - | - | - | - | - |
| orders/map-filter | - | - | - | - | - | - | - |
| orders/sort | - | - | - | - | - | - | - |
| hof/map-sum | 70.1 us | 203 us | 823 us | excl. | - | - | - |
| hof/filter-count | 82.7 us | 212 us | 976 us | 3.71 ms | - | - | - |
| hof/reduce | 282 us | 298 us | 1.76 ms | excl. | - | - | - |
| hof/tail-recursion | 66.9 us | 71.1 us | 670 us | 2.16 ms | - | - | - |
| hof/sort-fn | 988 us | 987 us | 20.38 ms | excl. | - | - | - |
| string/build | - | - | - | - | - | - | - |
| string/split | - | - | - | - | - | - | - |
| string/contains | - | - | - | - | - | - | - |
| string/length | - | - | - | - | - | - | - |
| regex/test | - | - | - | - | - | - | - |
| regex/replace | - | - | - | - | - | - | - |
| regex/match | - | - | - | - | - | - | - |
| group/sum | - | - | - | - | - | - | - |
| group/nested | - | - | - | - | - | - | - |
| sort/multi | - | - | - | - | - | - | - |
| sort/desc | - | - | - | - | - | - | - |
| transform/update | - | - | - | - | - | - | - |
| large/sum | - | - | - | - | - | - | - |
| large/filter | - | - | - | - | - | - | - |
| large/projection | - | - | - | - | - | - | - |
| large/index | - | - | - | - | - | - | - |
| large/numbers | - | - | - | - | - | - | - |
| large/range | - | - | - | - | - | - | - |

### End to end, JSON bytes to JSON bytes (median per evaluation)

| case | jsonata2rust doc | jsonata2rust serde | jsonata-core | jsonata | Java port | jsonata2js | reference jsonata (JS) |
|---|---|---|---|---|---|---|---|
| family/analytical | - | - | - | - | - | - | - |
| family/analytical-reduced | - | - | - | - | - | - | - |
| orders/field | - | - | - | - | - | - | - |
| orders/path | - | - | - | - | - | - | - |
| orders/predicate | - | - | - | - | - | - | - |
| orders/aggregate | - | - | - | - | - | - | - |
| orders/map-filter | - | - | - | - | - | - | - |
| orders/sort | - | - | - | - | - | - | - |
| hof/map-sum | 903 us | 3.19 ms | 3.57 ms | excl. | - | - | - |
| hof/filter-count | 949 us | 3.09 ms | 3.47 ms | 33.16 ms | - | - | - |
| hof/reduce | 391 us | 639 us | 2.65 ms | excl. | - | - | - |
| hof/tail-recursion | 165 us | 402 us | 1.09 ms | 7.91 ms | - | - | - |
| hof/sort-fn | 1.07 ms | 1.63 ms | 20.82 ms | excl. | - | - | - |
| string/build | - | - | - | - | - | - | - |
| string/split | - | - | - | - | - | - | - |
| string/contains | - | - | - | - | - | - | - |
| string/length | - | - | - | - | - | - | - |
| regex/test | - | - | - | - | - | - | - |
| regex/replace | - | - | - | - | - | - | - |
| regex/match | - | - | - | - | - | - | - |
| group/sum | - | - | - | - | - | - | - |
| group/nested | - | - | - | - | - | - | - |
| sort/multi | - | - | - | - | - | - | - |
| sort/desc | - | - | - | - | - | - | - |
| transform/update | - | - | - | - | - | - | - |
| large/sum | - | - | - | - | - | - | - |
| large/filter | - | - | - | - | - | - | - |
| large/projection | - | - | - | - | - | - | - |
| large/index | - | - | - | - | - | - | - |
| large/numbers | - | - | - | - | - | - | - |
| large/range | - | - | - | - | - | - | - |

### Compile time (median) and ingest / serialise (Rust crates)

| case | jsonata-core compile | jsonata compile | jsonata-core ingest | jsonata-core serialise |
|---|---|---|---|---|
| family/analytical | - | - | - | - |
| family/analytical-reduced | - | - | - | - |
| orders/field | - | - | - | - |
| orders/path | - | - | - | - |
| orders/predicate | - | - | - | - |
| orders/aggregate | - | - | - | - |
| orders/map-filter | - | - | - | - |
| orders/sort | - | - | - | - |
| hof/map-sum | 4.7 us | - | 2.68 ms | 64 ns |
| hof/filter-count | 5.9 us | 4.0 us | 2.43 ms | 57 ns |
| hof/reduce | 2.9 us | - | 320 us | 54 ns |
| hof/tail-recursion | 6.4 us | 4.8 us | 333 us | 53 ns |
| hof/sort-fn | 3.4 us | - | 338 us | 66 ns |
| string/build | - | - | - | - |
| string/split | - | - | - | - |
| string/contains | - | - | - | - |
| string/length | - | - | - | - |
| regex/test | - | - | - | - |
| regex/replace | - | - | - | - |
| regex/match | - | - | - | - |
| group/sum | - | - | - | - |
| group/nested | - | - | - | - |
| sort/multi | - | - | - | - |
| sort/desc | - | - | - | - |
| transform/update | - | - | - | - |
| large/sum | - | - | - | - |
| large/filter | - | - | - | - |
| large/projection | - | - | - | - |
| large/index | - | - | - | - |
| large/numbers | - | - | - | - |
| large/range | - | - | - | - |

### Speed relative to jsonata-core, evaluation only (>1x = the other implementation is slower)

| case | jsonata | Java port | jsonata2js | reference jsonata (JS) |
|---|---|---|---|---|
| family/analytical | - | - | - | - |
| family/analytical-reduced | - | - | - | - |
| orders/field | - | - | - | - |
| orders/path | - | - | - | - |
| orders/predicate | - | - | - | - |
| orders/aggregate | - | - | - | - |
| orders/map-filter | - | - | - | - |
| orders/sort | - | - | - | - |
| hof/map-sum | - | - | - | - |
| hof/filter-count | 3.8x | - | - | - |
| hof/reduce | - | - | - | - |
| hof/tail-recursion | 3.2x | - | - | - |
| hof/sort-fn | - | - | - | - |
| string/build | - | - | - | - |
| string/split | - | - | - | - |
| string/contains | - | - | - | - |
| string/length | - | - | - | - |
| regex/test | - | - | - | - |
| regex/replace | - | - | - | - |
| regex/match | - | - | - | - |
| group/sum | - | - | - | - |
| group/nested | - | - | - | - |
| sort/multi | - | - | - | - |
| sort/desc | - | - | - | - |
| transform/update | - | - | - | - |
| large/sum | - | - | - | - |
| large/filter | - | - | - | - |
| large/projection | - | - | - | - |
| large/index | - | - | - | - |
| large/numbers | - | - | - | - |
| large/range | - | - | - | - |

### Heap probe (counting allocator): bytes live after compile / added by ingested input / peak during compile+ingest+evaluate+serialise

| case | subject | compile retained | input retained | peak |
|---|---|---|---|---|
| hof/map-sum | jsonata2rust | 5.8 KiB | 1.00 MiB | 1.10 MiB |
| hof/map-sum | jsonata-core | 1.3 KiB | 2.01 MiB | 3.57 MiB |
| hof/filter-count | jsonata2rust | 6.4 KiB | 1.00 MiB | 1.07 MiB |
| hof/filter-count | jsonata-core | 1.6 KiB | 2.01 MiB | 3.57 MiB |
| hof/filter-count | jsonata | 4.8 KiB | n/a | 32.67 MiB |
| hof/reduce | jsonata2rust | 3.5 KiB | 160.2 KiB | 419.8 KiB |
| hof/reduce | jsonata-core | 603 B | 390.9 KiB | 860.3 KiB |
| hof/tail-recursion | jsonata2rust | 5.3 KiB | 128.8 KiB | 389.7 KiB |
| hof/tail-recursion | jsonata-core | 1.2 KiB | 323.9 KiB | 569.1 KiB |
| hof/tail-recursion | jsonata | 5.0 KiB | n/a | 5.79 MiB |
| hof/sort-fn | jsonata2rust | 4.2 KiB | 160.2 KiB | 637.3 KiB |
| hof/sort-fn | jsonata-core | 865 B | 390.9 KiB | 1.15 MiB |

### Excluded cases (the implementation cannot run the case or gives a different answer)

- jsonata / hof/map-sum: error: T1006 @ 5: Attempted to invoke a non-function
- jsonata / hof/reduce: error: T1006 @ 0: Attempted to invoke a non-function
- jsonata / hof/sort-fn: error: T1006 @ 0: Attempted to invoke a non-function
