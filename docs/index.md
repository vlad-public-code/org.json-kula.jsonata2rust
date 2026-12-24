# jsonata2rust documentation

Start with the [README](../README.md) (quick start, API guidance) and the crate docs
(`cargo doc --no-deps --open`).

| document | what it covers |
|---|---|
| [../SPEC.md](../SPEC.md) | the specification: purpose, architectural decisions D1 to D17, public API sketch, verification and performance method, milestones |
| [design.md](design.md) | the evaluator as built: pipeline, IR, name resolution, closure compilation, fusion, lambdas and tail calls, limits, `$eval`, deviations, the Cranelift kernels |
| [value-layer.md](value-layer.md) | the value model: 16-byte `Value`, arena, interner, shapes and inline caches, `Document` ingest, foreign (`serde_json`) values, serialisation, the `unsafe` surface |
| [frontend.md](frontend.md) | lexer, parser, optimizer, error catalogue and the front-end golden tests |
| [test-results.md](test-results.md) | results of every test suite with counts, commands and what each suite covers |
| [conformance.md](conformance.md) | the vendored official test suite, the runner and adapters, how the other two Rust crates score |
| [benchmarks.md](benchmarks.md) | benchmark methodology, machine, the newest run against `jsonata-core` 2.3.4 (section "Run 2026-12-21"), the final run after the hardening passes (2026-12-20), earlier runs against `jsonata` and the Java/JS ports |
| [rust-comparison.md](rust-comparison.md) | historical (2026-11-16, `jsonata-core` 2.2.14): jsonata2rust vs `jsonata-core` and `jsonata` 0.0.0, all 31 cases, evaluation and end to end |
| [perf-log.md](perf-log.md) | optimisation history: each optimisation with its measured before/after |
| [thread-safety.md](thread-safety.md) | the thread-safety contract (which types are `Send` / `Sync`, what may be shared), every lock and per-thread cache, the numbered requirements (TS-1 to TS-22, non-blocking NB-1 to NB-4) and the test matrix of `tests/concurrency.rs` |
| [memory-and-threads.md](memory-and-threads.md) | thread-safety stress tests (`tests/threads.rs`), allocation behaviour, memory footprints, comparison with the other Rust crates, Miri notes |
| [decisions.md](decisions.md) | resolution of SPEC section 11 (MSRV, date/time, public stages, name and licence), release decisions, security and memory decisions, what was deliberately not done |
| [../SECURITY.md](../SECURITY.md) | threat model, evaluating untrusted expressions, limits, reporting vulnerabilities |
| [../CHANGELOG.md](../CHANGELOG.md) | release notes |

## Tests and how to run them

| command | what it runs |
|---|---|
| `cargo test --release --features conformance-tests --lib --test conformance --test differential --test evaluator --test regressions --test security --test frontend_suite --test threads --test concurrency --test memory --test cross_port`, then `cargo test --release --features conformance-tests --doc` | the CI test set (cargo does not accept `--doc` together with the other targets) (`test-results.md` has the exact CI commands, the Cranelift variant and the counts) |
| `cargo test --release --features conformance-tests --test conformance` | the official JSONata suite, both input kinds. **`--features conformance-tests` is required**: without it the runner only runs its self-tests, so a plain `cargo test` does not check conformance |
| `J2R_CRANELIFT=1 cargo test --release --features conformance-tests,cranelift --test conformance --test jit` | the official suite with the Cranelift kernels, and the JIT tests (only `1` or `true` switch the kernels on; empty, `0` or other values leave them off) |
| `cargo test --release --features conformance-tests --test threads` | thread-safety stress tests (`J2R_STRESS=n` scales iterations) |
| `cargo test --release --features conformance-tests --test concurrency` (add `cranelift` to the features for ts56 to ts60) | the thread-safety requirements of `thread-safety.md`, one test per matrix case (`J2R_SCALING=1` adds the informational scaling case; `J2R_TEST_TIME_SCALE=n` widens the hang detectors) |
| `cargo test --release --features conformance-tests --test memory -- --nocapture --test-threads=1` | allocation and memory tests with a counting allocator (`J2R_MEM_BIG=1` adds the 50 MB case; `J2R_COMPARE_CRATES=1` runs the memory comparison with the other Rust crates, which is skipped otherwise) |
| `cargo test --release --test crates_conformance -- --adapter all` (without arguments it only prints its usage) | scores `jsonata` and `jsonata-core` on the same suite (slow; not in CI) |
| `cargo test --release --features conformance-tests --test cross_port` | byte-identical output of the shared benchmark case against the reference bytes in `benches/fixtures/expected` (slow) |
| `cargo bench --bench comparison` | criterion comparison with the other Rust crates (needs a lot of memory; `examples/ratio.rs` gives the published ratios) |
| `cargo run --release --example quickstart` (also `bindings`, `custom_function`, `threads`) | the examples |
| `MIRIFLAGS=-Zmiri-disable-isolation cargo +nightly miri test --test threads --features conformance-tests` | Miri over the thread tests (reduced iterations, slow); the CI job also runs the unit tests of the modules with `unsafe` |
