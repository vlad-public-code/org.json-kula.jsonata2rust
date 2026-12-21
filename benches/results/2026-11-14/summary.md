
### Evaluation only (median per evaluation; pre-parsed input where the implementation has one)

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

### End to end, JSON bytes to JSON bytes (median per evaluation)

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

### Compile time (median) and ingest / serialise (Rust crates)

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

### Speed relative to jsonata-core, evaluation only (>1x = the other implementation is slower)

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

### Heap probe (counting allocator): bytes live after compile / added by ingested input / peak during compile+ingest+evaluate+serialise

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

### Excluded cases (the implementation cannot run the case or gives a different answer)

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
