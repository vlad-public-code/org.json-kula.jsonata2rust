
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
| transform/update | 719 us | 1.28 ms | 63.52 ms | - | - | - | - |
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
| transform/update | 1.67 ms | 4.13 ms | 69.14 ms | - | - | - | - |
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
| transform/update | 6.0 us | - | 2.56 ms | 66 ns |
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
| transform/update | jsonata2rust | 14.2 KiB | 1.00 MiB | 3.14 MiB |
| transform/update | jsonata-core | 1.8 KiB | 2.01 MiB | 4.63 MiB |

### Excluded cases (the implementation cannot run the case or gives a different answer)

(none)
