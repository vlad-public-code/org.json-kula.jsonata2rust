# Raw benchmark and conformance results

Raw outputs cited by `README.md` and `docs/`. Not part of the published crate (`Cargo.toml` `exclude`).
All runs: one laptop (11th-gen Core i7, Windows 11), release profile; `machine.txt`, where present, records the
toolchain versions. Local paths in the logs are shown as `<repo>`, `<projects>` and `<home>`.

| path | contents | produced by |
|---|---|---|
| `2026-11-14/` | first full baseline: criterion estimates (`criterion/<case>/<impl>/new/estimates.json`) of `jsonata` 0.0.0, `jsonata-core` 2.2.14 and jsonata2rust, `comparison_meta.json` / `comparison.log`, the JS (`js_*.json`) and Java (`java_port.json`) port timings, conformance scores of the two other crates (`conformance_crates.txt`, `jsonata*.json`), `summary.md` / `summary.json`, `machine.txt`; `perf/` holds the `examples/perf.rs` outputs of the first optimisation pass | `powershell -ExecutionPolicy Bypass -File scripts\run_baselines.ps1 -Ours` (`perf/`: `cargo run --release --example perf`) |
| `2026-11-15/` | JS and Java port timings used for the Java / JS columns of the 2026-11-16 tables (the Rust step of this run stopped early, see `comparison.log`; its figures come from `2026-11-16-q*`) | `scripts\run_baselines.ps1` |
| `2026-11-16-q1` .. `-q9` | criterion estimates of the 2026-11-16 run, one slice of the cases per folder (`J2R_BENCH_CASES`; slices 6 to 9 with `J2R_BENCH_SKIP=jsonata`) | `scripts\run_baselines.ps1 -Ours -Skip js,java,conformance -Cases <slice>`; table: `node scripts/rust_comparison.js docs/rust-comparison.md benches/results/2026-11-16-q{1..9} --fallback benches/results/2026-11-14` |
| `2026-12-19/ratio/final-500ms.json` | jsonata2rust (closures and Cranelift) and `jsonata-core` 2.3.4, evaluation only, per case: `ours_s`, `jit_s`, `core_s` (seconds per evaluation) and `ratio` | `J2R_MS=500 J2R_RATIO_OUT=<file> cargo run --release --features cranelift --example ratio -- --both` |
| `2026-12-19/java_port.json` | Java port (jsonata-jvm-compiler 1.0.7-SNAPSHOT) timings | `scripts\run_baselines.ps1 -Skip js,rust,conformance` |
| `2026-12-19/conformance/jsonata-core-2.3.4.json` | official-suite results of `jsonata-core` 2.3.4, per case | `cargo test --release --test crates_conformance -- --adapter all --list-failures` (copied from `target/conformance/`) |
| `2026-12-20/ratio/final-500ms.json` | as `2026-12-19/ratio/`, on the tree of 2026-12-20 | `examples/ratio.rs`, command as above |
| `2026-12-20/conformance/ours.json` | official-suite results of jsonata2rust (1,686 / 1,686), per case | `cargo test --release --features conformance-tests --test conformance` (copied from `target/conformance/`) |
| `2026-12-21/ratio/` | `final-500ms.json`, `final-after-cleanups-500ms.json`, `final-after-kernel-500ms.json`: the three runs of 2026-12-21 (`docs/perf-log.md`, entries 7, 8 and 9) | `examples/ratio.rs`, command as above |
| `2026-12-21/java_port.json`, `java_port.log` | Java port, medians of three JVM runs (per-run values in `runs_*`) | three runs of `scripts\run_baselines.ps1 -Skip js,rust,conformance` |
| `2026-12-21/java-runs/` | the three runs (`java_port.runN.json`, `ours.runN.json` with logs), `analyze.js`, `vs-java.summary.json` | ours: `J2R_MS=500 J2R_RATIO_OUT=ours.json cargo run --release --features cranelift --example ratio -- --no-core --both`; then `node analyze.js <runs dir> benches/results/2026-12-19/java_port.json benches/results/2026-12-19/ratio/final-500ms.json <out dir>` |
| `2026-12-21/vs-java.md` | Java / jsonata2rust table built from `java-runs/` | `java-runs/analyze.js` |

Method and caveats of each run: `docs/benchmarks.md`. The paths of the JS and Java ports are configured as described
in `benches/ports/README.md`.
