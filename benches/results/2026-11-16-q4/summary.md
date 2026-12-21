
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
| string/build | 134 us | 237 us | 1.90 ms | excl. | - | - | - |
| string/split | 701 us | 752 us | 7.06 ms | excl. | - | - | - |
| string/contains | 140 us | 242 us | 1.02 ms | excl. | - | - | - |
| string/length | 54.1 us | 126 us | 191 us | excl. | - | - | - |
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
| hof/map-sum | - | - | - | - | - | - | - |
| hof/filter-count | - | - | - | - | - | - | - |
| hof/reduce | - | - | - | - | - | - | - |
| hof/tail-recursion | - | - | - | - | - | - | - |
| hof/sort-fn | - | - | - | - | - | - | - |
| string/build | 944 us | 2.99 ms | 4.53 ms | excl. | - | - | - |
| string/split | 1.51 ms | 3.55 ms | 9.24 ms | excl. | - | - | - |
| string/contains | 915 us | 2.87 ms | 3.57 ms | excl. | - | - | - |
| string/length | 848 us | 2.97 ms | 2.78 ms | excl. | - | - | - |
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
| hof/map-sum | - | - | - | - |
| hof/filter-count | - | - | - | - |
| hof/reduce | - | - | - | - |
| hof/tail-recursion | - | - | - | - |
| hof/sort-fn | - | - | - | - |
| string/build | 7.8 us | - | 2.56 ms | 3.1 us |
| string/split | 4.6 us | - | 2.54 ms | 54 ns |
| string/contains | 3.0 us | - | 2.51 ms | 257 ns |
| string/length | 2.4 us | - | 2.85 ms | 55 ns |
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
| string/build | jsonata2rust | 10.3 KiB | 1.00 MiB | 1.15 MiB |
| string/build | jsonata-core | 2.1 KiB | 2.01 MiB | 3.57 MiB |
| string/split | jsonata2rust | 6.8 KiB | 1.00 MiB | 2.98 MiB |
| string/split | jsonata-core | 1.1 KiB | 2.01 MiB | 3.57 MiB |
| string/contains | jsonata2rust | 4.5 KiB | 1.00 MiB | 1.04 MiB |
| string/contains | jsonata-core | 664 B | 2.01 MiB | 3.57 MiB |
| string/length | jsonata2rust | 3.8 KiB | 1.00 MiB | 1.25 MiB |
| string/length | jsonata-core | 564 B | 2.01 MiB | 3.57 MiB |

### Excluded cases (the implementation cannot run the case or gives a different answer)

- jsonata / string/build: error: T1006 @ 6: Attempted to invoke a non-function
- jsonata / string/split: error: T1006 @ 5: Attempted to invoke a non-function
- jsonata / string/contains: error: T1006 @ 13: Attempted to invoke a non-function
- jsonata / string/length: error: T1006 @ 8: Attempted to invoke a non-function
