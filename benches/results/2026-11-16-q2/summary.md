
### Evaluation only (median per evaluation; pre-parsed input where the implementation has one)

| case | jsonata2rust doc | jsonata2rust serde | jsonata-core | jsonata | Java port | jsonata2js | reference jsonata (JS) |
|---|---|---|---|---|---|---|---|
| family/analytical | - | - | - | - | - | - | - |
| family/analytical-reduced | - | - | - | - | - | - | - |
| orders/field | 118 ns | 182 ns | 465 ns | 12.6 us | - | - | - |
| orders/path | 22.8 us | 56.5 us | 81.6 us | 50.5 us | - | - | - |
| orders/predicate | 24.5 us | 62.8 us | 169 us | 485 us | - | - | - |
| orders/aggregate | 27.6 us | 70.6 us | 255 us | 710 us | - | - | - |
| orders/map-filter | 31.5 us | 59.4 us | 550 us | excl. | - | - | - |
| orders/sort | 59.5 us | 89.2 us | 550 us | excl. | - | - | - |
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
| orders/field | 109 us | 364 us | 373 us | 3.45 ms | - | - | - |
| orders/path | 260 us | 664 us | 675 us | 2.79 ms | - | - | - |
| orders/predicate | 284 us | 578 us | 674 us | 3.74 ms | - | - | - |
| orders/aggregate | 351 us | 443 us | 720 us | 3.71 ms | - | - | - |
| orders/map-filter | 469 us | 423 us | 1.15 ms | excl. | - | - | - |
| orders/sort | 511 us | 441 us | 1.08 ms | excl. | - | - | - |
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
| orders/field | 4.8 us | 2.1 us | 388 us | 47 ns |
| orders/path | 2.7 us | 1.5 us | 684 us | 6.7 us |
| orders/predicate | 3.9 us | 4.0 us | 476 us | 5.0 us |
| orders/aggregate | 7.3 us | 2.5 us | 457 us | 52 ns |
| orders/map-filter | 8.7 us | - | 636 us | 1.9 us |
| orders/sort | 4.4 us | - | 552 us | 47 ns |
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

### Speed relative to jsonata-core, evaluation only (>1x = the other implementation is slower)

| case | jsonata | Java port | jsonata2js | reference jsonata (JS) |
|---|---|---|---|---|
| family/analytical | - | - | - | - |
| family/analytical-reduced | - | - | - | - |
| orders/field | 27x | - | - | - |
| orders/path | 0.6x | - | - | - |
| orders/predicate | 2.9x | - | - | - |
| orders/aggregate | 2.8x | - | - | - |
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
| orders/field | jsonata2rust | 2.5 KiB | 128.6 KiB | 135.4 KiB |
| orders/field | jsonata-core | 635 B | 323.9 KiB | 568.5 KiB |
| orders/field | jsonata | 1.0 KiB | n/a | 3.47 MiB |
| orders/path | jsonata2rust | 2.4 KiB | 128.4 KiB | 200.5 KiB |
| orders/path | jsonata-core | 732 B | 323.9 KiB | 568.6 KiB |
| orders/path | jsonata | 748 B | n/a | 3.47 MiB |
| orders/predicate | jsonata2rust | 3.9 KiB | 128.3 KiB | 199.5 KiB |
| orders/predicate | jsonata-core | 1.1 KiB | 323.9 KiB | 569.0 KiB |
| orders/predicate | jsonata | 1.5 KiB | n/a | 3.47 MiB |
| orders/aggregate | jsonata2rust | 5.1 KiB | 128.3 KiB | 197.1 KiB |
| orders/aggregate | jsonata-core | 1.4 KiB | 323.9 KiB | 569.2 KiB |
| orders/aggregate | jsonata | 2.8 KiB | n/a | 4.43 MiB |
| orders/map-filter | jsonata2rust | 6.7 KiB | 128.4 KiB | 196.5 KiB |
| orders/map-filter | jsonata-core | 1.4 KiB | 323.9 KiB | 569.3 KiB |
| orders/sort | jsonata2rust | 4.5 KiB | 128.3 KiB | 210.3 KiB |
| orders/sort | jsonata-core | 1.3 KiB | 323.9 KiB | 569.1 KiB |

### Excluded cases (the implementation cannot run the case or gives a different answer)

- jsonata / orders/map-filter: error: T1006 @ 0: Attempted to invoke a non-function
- jsonata / orders/sort: panic: not implemented: Sorts not yet implemented
