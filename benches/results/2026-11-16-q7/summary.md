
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
| orders/sort | 57.4 us | 87.4 us | 139 us | - | - | - | - |
| hof/map-sum | - | - | - | - | - | - | - |
| hof/filter-count | - | - | - | - | - | - | - |
| hof/reduce | - | - | - | - | - | - | - |
| hof/tail-recursion | - | - | - | - | - | - | - |
| hof/sort-fn | 907 us | 912 us | 21.35 ms | - | - | - | - |
| string/build | - | - | - | - | - | - | - |
| string/split | - | - | - | - | - | - | - |
| string/contains | - | - | - | - | - | - | - |
| string/length | - | - | - | - | - | - | - |
| regex/test | - | - | - | - | - | - | - |
| regex/replace | - | - | - | - | - | - | - |
| regex/match | - | - | - | - | - | - | - |
| group/sum | - | - | - | - | - | - | - |
| group/nested | - | - | - | - | - | - | - |
| sort/multi | 498 us | 655 us | 1.79 ms | - | - | - | - |
| sort/desc | 197 us | 287 us | 519 us | - | - | - | - |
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
| orders/sort | 161 us | 418 us | 508 us | - | - | - | - |
| hof/map-sum | - | - | - | - | - | - | - |
| hof/filter-count | - | - | - | - | - | - | - |
| hof/reduce | - | - | - | - | - | - | - |
| hof/tail-recursion | - | - | - | - | - | - | - |
| hof/sort-fn | 1.01 ms | 1.35 ms | 21.04 ms | - | - | - | - |
| string/build | - | - | - | - | - | - | - |
| string/split | - | - | - | - | - | - | - |
| string/contains | - | - | - | - | - | - | - |
| string/length | - | - | - | - | - | - | - |
| regex/test | - | - | - | - | - | - | - |
| regex/replace | - | - | - | - | - | - | - |
| regex/match | - | - | - | - | - | - | - |
| group/sum | - | - | - | - | - | - | - |
| group/nested | - | - | - | - | - | - | - |
| sort/multi | 1.37 ms | 3.49 ms | 4.14 ms | - | - | - | - |
| sort/desc | 1.08 ms | 3.10 ms | 3.04 ms | - | - | - | - |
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
| orders/sort | 4.0 us | - | 348 us | 49 ns |
| hof/map-sum | - | - | - | - |
| hof/filter-count | - | - | - | - |
| hof/reduce | - | - | - | - |
| hof/tail-recursion | - | - | - | - |
| hof/sort-fn | 3.6 us | - | 321 us | 52 ns |
| string/build | - | - | - | - |
| string/split | - | - | - | - |
| string/contains | - | - | - | - |
| string/length | - | - | - | - |
| regex/test | - | - | - | - |
| regex/replace | - | - | - | - |
| regex/match | - | - | - | - |
| group/sum | - | - | - | - |
| group/nested | - | - | - | - |
| sort/multi | 4.3 us | - | 2.58 ms | 129 ns |
| sort/desc | 2.1 us | - | 2.60 ms | 48 ns |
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
| orders/sort | jsonata2rust | 4.5 KiB | 128.3 KiB | 210.3 KiB |
| orders/sort | jsonata-core | 1.3 KiB | 323.9 KiB | 569.1 KiB |
| hof/sort-fn | jsonata2rust | 4.2 KiB | 160.2 KiB | 637.3 KiB |
| hof/sort-fn | jsonata-core | 865 B | 390.9 KiB | 1.15 MiB |
| sort/multi | jsonata2rust | 5.2 KiB | 1.00 MiB | 2.01 MiB |
| sort/multi | jsonata-core | 1.4 KiB | 2.01 MiB | 3.57 MiB |
| sort/desc | jsonata2rust | 3.7 KiB | 1.00 MiB | 1.22 MiB |
| sort/desc | jsonata-core | 567 B | 2.01 MiB | 3.57 MiB |

### Excluded cases (the implementation cannot run the case or gives a different answer)

(none)
