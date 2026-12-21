Java port (jsonata-jvm-compiler-1.0.7-SNAPSHOT, same jar as 2026-12-19: no source newer than it) vs jsonata2rust on the final tree.
Evaluation only, `Document` input / Jackson `JsonNode`. Times: median of 3 runs. Java: median of 15 ~50 ms samples after a 1 s
warm-up, per run (`java_port.json`). Ours: `ratio --no-core --both`, `J2R_MS=500`, closures and closures+Cranelift interleaved in
10 ms batches, best batch, per run (`java-runs/ours.run*.json`). Each run = one Java JVM, then one `ratio` process.
Ratio = Java time / ours (above 1 = jsonata2rust faster). All 31 Java answers match `fixtures/expected`.

| case | Java 21 (jsonata-jvm-compiler) | jsonata2rust | jsonata2rust + Cranelift | Java / ours | Java / ours+Cranelift | 2026-12-19: Java / ours, ours+C | Java spread (max/min of 3 runs) |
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
| **geometric mean over 31 cases** | | | | **1.37x** | **2.04x** | 1.29x, 1.93x | |

Faster than Java (median): 20 of 31 with closures (2026-12-19: 19), 22 of 31 with Cranelift (23).

Per-run geometric means (Java / ours, Java / ours+Cranelift): run 1 1.44x / 2.14x, run 2 1.32x / 1.97x, run 3 1.37x / 2.04x.

Like-for-like with Java's **minimum** sample (median over runs of each run's minimum) instead of its median:
geometric mean 1.08x (closures) and 1.61x (Cranelift); 2026-12-19: 1.06x / 1.58x. Faster than Java on 16 / 20 of 31 cases.

Noise: Java per-case spread between the 3 runs is 1.04 to 1.89 (median 1.17; worst hof/sort-fn 1.89, group/sum 1.61,
orders/path 1.49, orders/predicate 1.46); ours 1.01 to 1.23 (most under 1.06). Ratios moving less than ~20% are noise.

Raw: `java_port.json` (medians of the runs, per-run values in `runs_*`), `java_port.log`, `java-runs/` (per-run Java and
ours JSON/logs, `analyze.js` that builds this table, `vs-java.summary.json`).
