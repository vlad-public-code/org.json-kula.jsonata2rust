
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
| hof/map-sum | - | - | - | - | - | - | - |
| hof/filter-count | - | - | - | - | - | - | - |
| hof/reduce | - | - | - | - | - | - | - |
| hof/tail-recursion | - | - | - | - | - | - | - |
| hof/sort-fn | - | - | - | - | - | - | - |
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
| large/sum | 16.4 us | 61.0 us | 76.5 us | - | - | - | - |
| large/filter | 47.7 us | 165 us | 255 us | - | - | - | - |
| large/projection | 169 us | 357 us | 1.14 ms | - | - | - | - |
| large/index | 204 ns | 289 ns | 876 ns | - | - | - | - |
| large/numbers | 254 us | 277 us | 813 us | - | - | - | - |
| large/range | 282 us | 285 us | 1.30 ms | - | - | - | - |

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
| hof/map-sum | - | - | - | - | - | - | - |
| hof/filter-count | - | - | - | - | - | - | - |
| hof/reduce | - | - | - | - | - | - | - |
| hof/tail-recursion | - | - | - | - | - | - | - |
| hof/sort-fn | - | - | - | - | - | - | - |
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
| large/sum | 796 us | 2.79 ms | 2.68 ms | - | - | - | - |
| large/filter | 858 us | 2.93 ms | 2.84 ms | - | - | - | - |
| large/projection | 1.16 ms | 3.29 ms | 4.07 ms | - | - | - | - |
| large/index | 801 us | 3.13 ms | 2.61 ms | - | - | - | - |
| large/numbers | 362 us | 673 us | 1.16 ms | - | - | - | - |
| large/range | 391 us | 670 us | 1.68 ms | - | - | - | - |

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
| hof/map-sum | - | - | - | - |
| hof/filter-count | - | - | - | - |
| hof/reduce | - | - | - | - |
| hof/tail-recursion | - | - | - | - |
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
| large/sum | 1.7 us | - | 2.54 ms | 58 ns |
| large/filter | 4.2 us | - | 2.46 ms | 52 ns |
| large/projection | 3.9 us | - | 3.01 ms | 109 us |
| large/index | 4.2 us | - | 2.57 ms | 77 ns |
| large/numbers | 4.5 us | - | 315 us | 77 ns |
| large/range | 3.0 us | - | 319 us | 54 ns |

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
| hof/filter-count | - | - | - | - |
| hof/reduce | - | - | - | - |
| hof/tail-recursion | - | - | - | - |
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
| large/sum | jsonata2rust | 3.0 KiB | 1.00 MiB | 1.04 MiB |
| large/sum | jsonata-core | 429 B | 2.01 MiB | 3.57 MiB |
| large/filter | jsonata2rust | 5.1 KiB | 1.00 MiB | 1.07 MiB |
| large/filter | jsonata-core | 1.1 KiB | 2.01 MiB | 3.57 MiB |
| large/projection | jsonata2rust | 4.8 KiB | 1.00 MiB | 1.35 MiB |
| large/projection | jsonata-core | 1.3 KiB | 2.01 MiB | 3.57 MiB |
| large/index | jsonata2rust | 3.8 KiB | 1.00 MiB | 1.04 MiB |
| large/index | jsonata-core | 1.1 KiB | 2.01 MiB | 3.57 MiB |
| large/numbers | jsonata2rust | 6.8 KiB | 160.2 KiB | 423.1 KiB |
| large/numbers | jsonata-core | 1.2 KiB | 390.9 KiB | 861.0 KiB |
| large/range | jsonata2rust | 4.1 KiB | 160.4 KiB | 645.2 KiB |
| large/range | jsonata-core | 680 B | 390.9 KiB | 1.53 MiB |

### Excluded cases (the implementation cannot run the case or gives a different answer)

(none)
