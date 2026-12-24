# Test results

Results of the test suites of this repository **as of 2026-12-20** (counts updated for the changes of 2026-12-21,
2026-12-23, 2026-12-24 and 0.1.1, see the end of this page), measured with rustc 1.97.1 (release profile,
`lto = "fat"`) on Windows 11 x86_64, on the final tree after the performance passes and the seven
hardening passes that followed them (`perf-log.md`). Every command below is the exact command that produced the row and the one CI
runs (`.github/workflows/ci.yml`).

All suites pass. The rule for a change is: the official suite stays at **1,686 / 1,686 in both input kinds, with and
without the Cranelift option**, and nothing else regresses.

## Summary

Counts are the same in the default build and with `--features cranelift` (with `J2R_CRANELIFT=1` for the
conformance target), except where a second figure is given.

| suite | what it checks | tests | result |
|---|---|---|---|
| official JSONata suite (jsonata 2.2.2) | 102 groups, 1,686 cases, each run from a `Document` and from a `serde_json::Value` | 1,686 cases (6 tests) | **1,686 / 1,686** (0 fail, 0 panic, 0 timeout, 0 unsupported, 0 crash) |
| official suite with `with_cranelift(true)` | the same, every expression compiled with the Cranelift option (`J2R_CRANELIFT=1`) | 1,686 cases (6 tests) | **1,686 / 1,686** |
| unit tests (`--lib`) | lexer, parser, optimizer, value layer, arena, shapes, built-ins, date/time, number formatting, regex translation; with `cranelift` also the JIT layout probe, code-generation panic handling and the single finalization of an expression's kernels | 94 (+1 ignored); **99 (+1 ignored)** with `cranelift` | pass (the ignored one is the `ingest_throughput` benchmark) |
| `differential` | every fused / specialised evaluation path against the generic reference compiler (`compile_reference`) | 3 tests, about 810 expressions x 33 inputs (26,730 comparisons on 2026-12-23; the test prints the exact count), plus a test that shadows `$exists` / `$not` / `$boolean` / `$contains` at run time inside path predicates | pass |
| `jit` | Cranelift kernels against the closure path and the reference compiler, incl. deopt cases (NaN, strings, nested arrays, foreign input, missing fields, dictionary-mode objects, shadowed built-ins, concurrent use); the target is empty without the `cranelift` feature | 18 (with `cranelift`) | pass |
| `evaluator` | the public API, bindings, native functions, limits, errors, native-stack guard | 13 | pass |
| `regressions` | regression tests: panics, engine mixing, arity, regex translation, deep inputs and limits (compiler, value layer, built-ins, JIT) | 52 | pass |
| `security` | hostile expressions and inputs: shared-substructure values, single built-ins past the arena limit, nested `$eval`, compile-time bounds, picture strings, untrusted preset, re-entrancy, natives returning foreign values (abort-type cases in a child process) | 22 | pass |
| `frontend_suite` | front-end golden file (`tests/frontend_golden.jsonl`): parse trees and error codes | 3 | pass |
| `threads` | thread safety: 16 threads x thousands of iterations, golden comparison, deadlock watchdog | 11 | pass |
| `concurrency` | the thread-safety requirements of [thread-safety.md](thread-safety.md), one test per case of its matrix: concurrent compile (different and identical sources, errors), the same and different expressions on shared and own documents and bindings, every `evaluate*` entry point, the differential corpus under 8 threads, `$eval` / regex / date-time / clock / `$random` isolation, limits, panics and errors per evaluation, engine isolation, drops while others run, the shape table under concurrent ingest and at its caps, live-heap growth (child process), and the non-blocking cases (threads blocked inside a native, in a timed-out loop, in a huge compile; re-entrant natives) | 55; **60** with `cranelift` | pass |
| `memory` | system allocations per steady-state evaluation (counting global allocator), footprints, linear growth of accumulators, tail calls and group-by, scratch retention, engine growth caps, leak and drop checks | 29; **30** with `cranelift` (`jit_expression_footprint`) | pass |
| `cross_port` | byte-identical output of the shared benchmark fixture against the reference bytes | 1 | pass |
| `owned` | `evaluate_owned` / `evaluate_serde_owned`: scalars, string constants, containers, `undefined` as `None`, function and regex values, results that outlive the scratch, the expression and the input and leave their thread, error codes, the `D1015` cap for shared sub-values, equality with `evaluate` + `to_serde`; with `cranelift` the same results from Cranelift-compiled expressions | 11; **12** with `cranelift` | pass |
| doc tests | every example in the crate docs, incl. 4 `compile_fail` tests proving the compiler internals are not reachable, 5 proving that a `Scratch`, its arena and a `Ctx` cannot be shared with or used from another thread and 1 proving that a result cannot outlive a temporary expression | 25 | pass |
| `crates_conformance` | the same official suite scored against the other Rust crates (for context; run by hand) | `jsonata-core` 2.3.4: **1,674 / 1,686** (2026-12-19); `jsonata` 0.0.0: **767 / 1,686** (2026-11-14) | informational |

Raw conformance results: `benches/results/2026-12-20/conformance/ours.json` (jsonata2rust) and
`benches/results/2026-12-19/conformance/jsonata-core-2.3.4.json`.

## Commands

The official suite runs only with the `conformance-tests` feature (it switches on this crate's adapter in the test runner). A
plain `cargo test` builds `tests/conformance.rs` without it and runs only the runner's self-tests and a test that prints
"official JSONata suite SKIPPED", so it does **not** check conformance. Commands are given for bash; in PowerShell set the variable first
(`$env:J2R_CRANELIFT = "1"`) and drop the prefix.

```
# the quick set: everything except scoring the other crates (CI "test" job)
cargo test --release --features conformance-tests --lib --test conformance --test differential --test evaluator \
    --test regressions --test security --test frontend_suite --test threads --test concurrency --test memory --test cross_port \
    --test owned
# its doc tests (cargo refuses `--doc` together with other target options)
cargo test --release --features conformance-tests --doc

# the official suite alone
cargo test --release --features conformance-tests --test conformance

# the same set with the Cranelift option on (needs Rust 1.97; CI "cranelift" job)
J2R_CRANELIFT=1 cargo test --release --features conformance-tests,cranelift --lib --test conformance --test differential \
    --test evaluator --test regressions --test security --test frontend_suite --test threads --test concurrency \
    --test memory --test cross_port --test owned --test jit

# scoring the other Rust crates (slow, memory hungry: see docs/conformance.md); not in CI
cargo test --release --features conformance-tests --test crates_conformance -- --adapter jsonata-core
```

`tests/memory.rs::comparison_with_other_crates` (the memory table of the other Rust crates in
`memory-and-threads.md`) is opt-in since 2026-12-21: it evaluates the `jsonata` 0.0.0 crate, which keeps about 75 to
105 MB per evaluation until its arena is dropped, so without `J2R_COMPARE_CRATES=1` it prints "SKIPPED" and
passes (it still counts in the `memory` totals). To produce the table:

```
J2R_COMPARE_CRATES=1 cargo test --release --features conformance-tests --test memory comparison_with_other_crates -- --nocapture
```

Do not run a bare `cargo test --features conformance-tests` (all targets) on a small machine anyway: the benchmark
harness and the other crates build as well. `crates_conformance` without arguments only prints its usage.

A few tests of `regressions` and `security` check wall-clock bounds (seconds; they catch work that does not stop,
such as a missing limit poll). The bounds are 10 times larger in a debug build, and `J2R_TEST_TIME_SCALE=<n>`
multiplies them by `n` on a slow or shared machine.

## Tested platforms

The results above the section "Linux (Podman) verification" come from **Windows 11 x86_64** (MSVC). On
2026-12-21 the jobs of the CI workflow were also run **locally in Linux containers** (Podman, see
[the section below](#linux-podman-verification-2026-12-21)): x86_64 glibc, x86_64 musl and aarch64 glibc under
QEMU user-mode emulation, plus the MSRV checks, Miri and `cargo-deny`. All pass, with the same counts as on Windows.
The workflow runs on GitHub-hosted runners (see [the section below](#github-actions-2026-12-23)).

| platform | status |
|---|---|
| Windows 11 x86_64 (MSVC) | every suite, both official-suite modes (this page); on GitHub (`windows-latest`) the `test` and `cranelift` jobs pass |
| Linux x86_64, glibc | every CI job passes on GitHub (`ubuntu-latest`); also in a local Debian container: quick set, Cranelift set, doc tests, fmt, clippy, rustdoc, examples, MSRV, Miri, `cargo-deny`, package |
| Linux x86_64, musl (static target) | build; the whole Cranelift test set; official suite 1,686 / 1,686 with and without Cranelift (local container) |
| Linux aarch64, glibc (QEMU emulation, not real hardware) | build; the whole Cranelift test set (unit, jit, memory, threads, differential, regressions, security, evaluator, front end, cross-port); official suite 1,686 / 1,686 with and without Cranelift (the layout probe passes, the aarch64 kernels run; local container) |
| macOS arm64 (GitHub-hosted `macos-latest`, workflow `macOS`) | both jobs passed (2026-12-23, commit `b265b61`): `test` (default mode) and `cranelift` (the whole Cranelift set incl. the official suite with `J2R_CRANELIFT=1`), so the aarch64 kernels under `MAP_JIT` and the macOS stack-bounds code ran |
| macOS x86_64, Windows on ARM, Android, the BSDs | **not run** (the BSD branch never compiled) |

## GitHub Actions, 2026-12-23

Two workflows run on every push to `main`.

* `.github/workflows/ci.yml`: all 11 jobs passed in the runs on commit `b265b61` (2026-12-23) and on commit
  `a18a7de` (2026-12-24, the first with the concurrency tests): `fmt`, `clippy` (also denying undocumented
  `unsafe` blocks), `doc`, `msrv` (1.85.0), `msrv-cranelift` (1.97.0), `deny`, `miri`, and `test` and `cranelift`
  on `ubuntu-latest` and `windows-latest`.
* `.github/workflows/macos.yml`: the same two test jobs on a hosted macOS arm64 runner (`macos-latest`); both
  passed in the run on commit `b265b61`, the first time the default-mode tests ran on macOS. They are a separate
  workflow because hosted macOS runners are sometimes not available ("The job was not acquired by Runner of type
  hosted"): while they were part of `ci.yml` that turned the main run red even though every other job passed
  (runs of 2026-12-22 and 2026-12-23; a job-level `continue-on-error` did not prevent it). If a macOS run is
  cancelled for lack of a runner, re-run that workflow from the Actions tab. The runs on `a18a7de` and `157ffb1` were cancelled
  that way (neither job got a runner). On `a59e865` (2026-12-24) the macOS `test` job ran and passed, including
  the concurrency suite (55 tests) on macOS arm64; the macOS `cranelift` job was cancelled again, so the 5 extra
  concurrency tests that need the `cranelift` feature have not run on macOS.

The first run (2026-12-21) stopped at a YAML error in the workflow file.

## Linux (Podman) verification, 2026-12-21

Run on the Windows 11 laptop in a Podman 6.2 machine (WSL2, Fedora-based `machine-os` 6.2, 4 CPUs, about 7.8 GB),
one container at a time, `CARGO_BUILD_JOBS=2`, the sources copied into a volume (no `target/`). Images: the official
`rust` images from Docker Hub (Debian based, glibc). The commands are those of `.github/workflows/ci.yml` unless
noted. Durations are wall-clock in that VM, including compilation; they are not comparable with GitHub runners.

| job (ci.yml) | image | command | result |
|---|---|---|---|
| build | `rust:1.100.1` (amd64) | `cargo build`; `cargo build --no-default-features`; `cargo build --features cranelift` | pass (1 min) |
| `test` | `rust:1.100.1` | the quick set without `--doc` (as on this page) | pass: unit 92 + 1 ignored, official suite 1,686 / 1,686, differential 2, evaluator 13, regressions 51, security 22, frontend 3, threads 11, memory 29, cross_port 1 (4.5 min) |
| `test` (doc) | `rust:1.100.1` | `cargo test --release --features conformance-tests --doc` | pass, 14 |
| `cranelift` | `rust:1.100.1` | `J2R_CRANELIFT=1 cargo test --release --features conformance-tests,cranelift ... --test jit` | pass: unit 95 + 1 ignored, jit 17, memory 30, the rest as above; official suite 1,686 / 1,686 with Cranelift and 1,686 / 1,686 without (11 min) |
| `fmt`, `clippy`, `doc` | `rust:1.100.1` | `cargo fmt --all -- --check`; the clippy gate; `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --features cranelift`; the four examples | pass (clippy: style warnings only, among them the deprecated Cranelift `*_imm` builders) |
| `msrv` | `rust:1.85.0` | `cargo check --lib --locked`; the same with `--no-default-features`; also `cargo build --locked` | pass. The unit tests cannot be built with 1.85: dev-dependencies need newer compilers (`criterion` 0.8.2 needs 1.86, `jsonata-core`'s `simd-json` / `psm` 1.88), so the MSRV applies to the library only, as the job already checks |
| `msrv-cranelift` | `rust:1.97.0` | `cargo check --lib --locked --features cranelift` | pass |
| `miri` | `rust:1.100.1` + nightly 1.103.0 (2026-12-20) | both steps of the job | **failed at first** (Miri cannot call `pthread_getattr_np`; then a test that needs hours there; then a leak report); fixed, see below; now pass: 26 + 2 ignored in 2.5 min, threads 9 in 1.7 min, no undefined behaviour and no leak reported |
| `deny` | `rust:1.100.1` + `cargo-deny` 0.22.3 | `cargo deny check advisories bans licenses sources` | **failed at first**: yanked `serde` / `serde_core` / `serde_derive` 1.0.229 and `pin-project-lite` 0.2.17 in `Cargo.lock`; after `cargo update -p` of those (1.0.230, 0.2.19): advisories ok, bans ok (duplicate `hashbrown`, `mach2`, `windows-sys`: warnings), licenses ok, sources ok. No RustSec vulnerability or unmaintained notice for the graph on 2026-12-21 |
| package | `rust:1.100.1` | `cargo package --list`; `cargo publish --dry-run --allow-dirty` | pass: 1,510 files (1,349 of them the official suite), 2.8 MiB, 652 KiB compressed; the dry run verifies and stops before upload |
| musl | `rust:1.100.1` + `musl-tools` | `cargo build --target x86_64-unknown-linux-musl` (default and `cranelift`); `cargo test --release --target x86_64-unknown-linux-musl --features conformance-tests,cranelift --lib --test evaluator --test security --test threads --test jit --test memory --test regressions`; the official suite with `J2R_CRANELIFT=1` | pass, counts as on glibc (13 min). `threads` takes 56 s instead of under 1 s (musl's allocator under 16 threads) |
| aarch64 | `rust:1.100.1` (arm64), `--platform linux/arm64`, QEMU user mode of the Podman machine | `cargo build --features cranelift`; `cargo test --release --features conformance-tests,cranelift --lib --test jit --test security --test evaluator`; the official suite with `J2R_CRANELIFT=1` | pass: unit 95 + 1 ignored, jit 17, security 22, evaluator 13, official suite 1,686 / 1,686 (50 min, of which 9 for the debug build). After the fixes, a second run with `J2R_CRANELIFT=1` over `--lib --test jit --test security --test evaluator --test memory --test threads --test differential --test regressions --test cross_port --test frontend_suite`: all pass with the x86_64 counts (memory 30, threads 11, differential 2, regressions 51), and the official suite 1,686 / 1,686 without Cranelift too (24 min). Release profile with `lto = off`, `codegen-units = 16`, `debug = 0` set through `CARGO_PROFILE_RELEASE_*` to keep compilation under emulation tolerable) |
| benchmark | `rust:1.100.1` | `J2R_MS=100 cargo run --release --features cranelift --example ratio -- --both` | runs, all 31 cases give the same answer in the three implementations (the timings of a VM are not published) |

Fixes made because of this run (none changes behaviour outside Miri, except the signature cache, which only
stops leaking duplicates):

* `runtime::ctx::current_stack_bounds`: the OS queries are compiled out under `cfg(miri)` (Miri reports
  `pthread_getattr_np` as an unsupported foreign function); the stack guard then uses its documented
  fixed-budget fallback.
* `runtime::arena::tests::wide_objects_and_colliding_keys` is `#[cfg_attr(miri, ignore)]`: it hashes about
  8 million generated keys to find 2,000 collisions, which did not finish in 90 minutes under Miri; it tests hash
  quality, not `unsafe` code.
* `compile::call::native_sig`: Miri's leak check reported built-in signatures leaked twice when several threads
  compiled the same built-in for the first time at once (each parsed and leaked a copy, only one stayed in the
  cache). The cache is now checked again under the write lock before parsing.
* `Cargo.lock`: yanked `serde` 1.0.229 and `pin-project-lite` 0.2.17 updated.
* `Cargo.toml`: `homepage` removed (cargo 1.100 warns that it repeats `repository`).
* `ci.yml`, job `test`: the command ended in `--doc` together with `--lib` and `--test` targets, which cargo
  rejects (`error: can't mix --doc with other target selecting options`), so the job could never have passed;
  the doc tests are now a separate step (the same correction on this page and in `index.md`).
* `ci.yml`: a 60-minute timeout on the first Miri step, and a comment on what Miri skips.

After the fixes the x86_64 glibc jobs were run again (both test sets, both official-suite modes 1,686 / 1,686,
fmt, clippy, rustdoc: pass), as were Miri, `cargo-deny` and the MSRV checks.

### Re-run on the final tree (2026-12-21, after perf-log entry 8)

The tree after the cleanups of perf-log entry 8 (fancy-regex 0.21, one finalize per JIT expression with late-bound
kernel entry points, the `*_imm_s` / `*_imm_u` Cranelift builders, the regex-literal error message, the stricter
`J2R_CRANELIFT`) was run again, with a fresh copy of the sources, with the same images and scripts. No new problem
was found and nothing had to be changed.

| job | result |
|---|---|
| builds (default, `--no-default-features`, `cranelift`), x86_64 glibc | pass, **no warnings** (the Cranelift deprecation warnings are gone) |
| `test` (2 steps) | unit 92 + 1 ignored, conformance 6, differential 2, evaluator 13, regressions 51, security 22, frontend 3, threads 11, memory 29, cross_port 1; doc 14 |
| `cranelift` (`J2R_CRANELIFT=1`) | unit 97 + 1 ignored, conformance 6, jit 17, memory 30, the rest as above; official suite 1,686 / 1,686 with Cranelift and 1,686 / 1,686 without |
| fmt, clippy gate, rustdoc `-D warnings`, the four examples | pass (clippy: 39 style warnings in the library, no error) |
| package | 1,510 files, 2.8 MiB, 662 KiB compressed; `cargo publish --dry-run` verifies and stops before upload |
| `msrv` (1.85.0), `msrv-cranelift` (1.97.0) | pass (fancy-regex 0.21 builds with 1.85) |
| `miri` (nightly 1.103.0) | pass: 26 + 2 ignored, threads 9; no undefined behaviour, no leak |
| `deny` (0.22.3) | advisories ok, bans ok (duplicate `hashbrown`, `mach2`, `windows-sys`: warnings), licenses ok, sources ok; `fancy-regex` 0.21.0 is the only version in the lock |
| musl (`x86_64-unknown-linux-musl`) | builds; the whole Cranelift set with `J2R_CRANELIFT=1` (unit 97 + 1, conformance 6, jit 17, memory 30, threads 11, differential 2, regressions 51, security 22, evaluator 13, frontend 3, cross_port 1); official suite 1,686 / 1,686 in both modes (12 min) |
| aarch64 (QEMU, `rust:1.100.1` arm64) | `cargo build --features cranelift`: no warnings; the whole Cranelift set with `J2R_CRANELIFT=1` (unit 97 + 1 ignored incl. the new one-finalize and unbound-entry tests, conformance 6, jit 17, memory 30, threads 11, differential 2, regressions 51, security 22, evaluator 13, frontend 3, cross_port 1); official suite 1,686 / 1,686 with Cranelift and without (21 min). So the late-bound kernel entry points and the `_s` / `_u` builders also hold on aarch64 |

Not covered by these local container runs: macOS (it runs on GitHub, see above; macOS x86_64 has not been run at
all), Windows on ARM, real aarch64 hardware (QEMU user mode emulates the instruction set,
not the memory model or the instruction cache of a real core), Android, the BSDs, 32-bit and big-endian targets
(the JIT turns itself off there by design), and the GitHub-hosted runners themselves (actions, caching, the
`cargo-deny-action` image).

## What the suites cover

* **Official suite** (`tests/test-suite`, vendored unmodified from jsonata 2.2.2; the runner is `tests/common`, see
  `conformance.md`). Compares results by deep equality and error *codes* (and tokens / messages for implementations that
  report exact messages, which jsonata2rust does). Positions are not compared. Each case runs in its own large-stack
  thread with `catch_unwind` and a wall-clock budget. Both input kinds are evaluated for every case and any difference
  between them is a failure.
* **Differential** (`tests/differential.rs`): the closure compiler has many specialised paths (fused aggregates, filters,
  group-by, order-by, field operands, direct lambda calls, ...). `Engine::compile_reference` compiles the same IR with all of
  them switched off. Every expression runs over missing, scalar, empty, array-valued, nested and heterogeneous inputs with both
  compilers, and results or error codes must be identical. The single-pass path kernel (perf-log entry 9) has its own block
  of expressions (nested arrays, missing fields and `null` mid-path, singleton and empty arrays, index vs boolean predicates,
  last-step arrays, errors on a later item, the `@` / `#` / `%` / `$` forms that must not use it, `$eval` text) and a test that
  makes a statically boolean predicate answer a non-boolean at run time (`Bindings::set_function` shadowing a built-in).
  `regressions` adds a third arm: most of its cases are also
  compiled with limits (the guarded mode, without the optimizer and fused paths) and must agree.
* **JIT** (`tests/jit.rs`): same idea for the Cranelift kernels, with inputs chosen to make a kernel deoptimise.
  The deopt contract (the closure path reruns and gives the exact result and error) is what is being tested.
* **Security** (`tests/security.rs`): hostile expressions and inputs (proofs of concept of resource exhaustion and
  unsound inputs), each ending in a limit error or a small result; cases that used to abort the process run in a child process.
* **Memory** (`tests/memory.rs`): a counting allocator checks the number of *system* allocations per steady-state evaluation
  against a table of ceilings (`STEADY`, see `memory-and-threads.md`), the footprint of a `Document`, scratch growth, reuse and
  release, linear memory for accumulators, tail recursion and group-by, the engine growth caps, and that registering native
  functions leaks only what is documented.
* **Threads** (`tests/threads.rs`): shared `Engine` / `Expression` / `Document` across threads, concurrent compile and ingest,
  `Scratch` moved between threads; reduced versions ran under Miri on 2026-11-14 (see `memory-and-threads.md`).
* **Concurrency** (`tests/concurrency.rs`): the requirements TS-1 to TS-22 and NB-1 to NB-4 of
  [thread-safety.md](thread-safety.md), one test per row of its matrix (`ts01` to `ts60`; `ts56` to `ts60` need
  `cranelift`). Threads start at barriers; a thread blocked inside a native is detected through a gate (mutex and
  condition variable), and every other thread's work must complete *before* the gate opens, with a timeout only as the
  failure detector; each test runs under a watchdog. Results are compared with the same evaluation run alone. The two
  memory cases run in a child process with a counting allocator. `J2R_SCALING=1` enables the informational scaling
  case (`ts55`).

## Other checks

| check | result (2026-12-20) |
|---|---|
| `cargo fmt --all -- --check` | clean |
| `cargo clippy --all-targets --features conformance-tests,cranelift -- -D clippy::correctness -D clippy::suspicious -D clippy::undocumented_unsafe_blocks` (the CI gate) | no errors; style warnings remain (30 in the library on 2026-12-23) |
| `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --features cranelift` | clean |
| `cargo build --no-default-features` and `cargo build` | build, no warnings |
| `cargo +1.85 check --lib --locked` (with and without default features), `cargo +1.97 check --lib --locked --features cranelift` | pass on 2026-12-21 in Linux containers (`rust:1.85.0`, `rust:1.97.0`), see below |

## Performance results

Not part of the test suites; see [benchmarks.md](benchmarks.md) (section "Run 2026-12-21") and
[perf-log.md](perf-log.md). The changes of perf-log entry 7 (2026-12-21) were checked with the same gates: the
library and the listed test targets, the official suite 1,686 / 1,686 in default and `J2R_CRANELIFT=1` mode, doc
tests, clippy (correctness, suspicious), `cargo build` with and without default features; all counts as above.
So were those of perf-log entry 9 (single-pass path kernel, 2026-12-21): the Cranelift test set (unit 97 + 1 ignored,
jit 17, differential 3, regressions 51, evaluator 13, frontend 3, memory 30, threads 11, cross_port 1, security 22),
the official suite 1,686 / 1,686 in both modes, doc tests 14, `cargo fmt --check`, clippy (correctness, suspicious; no
new style warnings in the changed code), rustdoc with `-D warnings`, `cargo build` with and without default features.
The rows of "Tested platforms" predate that entry (differential was 2 tests then).

The changes of perf-log entry 8 (2026-12-21: accurate message for regex literals that do not compile, the
opt-in `comparison_with_other_crates`, `J2R_CRANELIFT` read as `1`/`true` only, the non-deprecated Cranelift
builders, `fancy-regex` 0.21, one finalization per JIT expression) were checked with the full gate set on Windows
twice, after the `fancy-regex` upgrade and again on the final tree: the test command of the Cranelift job without
`J2R_CRANELIFT` (`--lib` and the nine test targets), the official suite 1,686 / 1,686 in default and
`J2R_CRANELIFT=1` mode, `cargo build` with and without default features, fmt, the clippy gate, doc tests and
rustdoc with `-D warnings`. They were not re-run in the Linux containers; `fancy-regex` 0.21 needs Rust 1.66, below
the MSRV.

### Changes of 2026-12-23

`$count` over a filter that keeps exactly one item that is an array (that result is the array itself) now counts the
array's items in the fused and Cranelift paths too; new differential inputs with arrays of arrays (33 inputs, 26,730
comparisons), a JIT test of the same shapes, unit tests of the arena's in-place extension (in the Miri filter),
`$toMillis` rolling a day past the end of the month over as V8 does, a test pinning the whole-character treatment of
emoji (`docs/design.md`, deviations), scaled wall-clock bounds, `RegexData` without public regex-engine types. Checked
on Windows with: the Cranelift test set without `J2R_CRANELIFT` (unit 99 + 1 ignored, jit 18, differential 3,
regressions 52, evaluator 13, frontend 3, memory 30, threads 11, cross_port 1, security 22), unit 94 + 1 ignored
without `cranelift`, the official suite 1,686 / 1,686 in default and `J2R_CRANELIFT=1` mode, doc tests 14,
`cargo fmt --check`, the clippy gate (now also `-D clippy::undocumented_unsafe_blocks`), rustdoc with `-D warnings`,
`cargo build` with and without default features, the examples, and `cargo test --no-run` over all targets.

### Changes of 2026-12-24

Thread safety: `docs/thread-safety.md` (contract, locks, requirements TS-1 to TS-22 and NB-1 to NB-4,
matrix), `tests/concurrency.rs` (55 tests, 60 with `cranelift`), 5 `compile_fail` doc tests on
`Scratch` and `Ctx` (doc tests 20), the differential corpus moved to `tests/corpus/differential.rs`
(shared by `differential` and `concurrency`), and release / acquire ordering for the native
generation read by `$eval`. Checked on Windows with: the Cranelift test set without
`J2R_CRANELIFT` plus `concurrency` (unit 99 + 1 ignored, jit 18, differential 3, regressions 52,
evaluator 13, frontend 3, memory 30, threads 11, cross_port 1, security 22, concurrency 60), the
official suite 1,686 / 1,686 in default and `J2R_CRANELIFT=1` mode, doc tests 20, `cargo fmt --check`,
the clippy gate, rustdoc with `-D warnings`, `cargo build` with and without default features and
`cargo test --no-run` over all targets. `concurrency` was also run 10 times in a row in each of:
release, release with `cranelift`, debug with `cranelift` (Windows), release in both feature sets
(Linux x86_64 container, `rust:1.100.1`), and once under ThreadSanitizer with and without
`cranelift`, together with `threads` (nightly, `-Zbuild-std`; no report). Details in
[thread-safety.md](thread-safety.md), section 5.

### Changes for 0.1.1 (unreleased)

`Expression::evaluate_owned` and `Expression::evaluate_serde_owned` (owned `serde_json::Value`
results), the new `owned` target (`tests/owned.rs`: 11 tests, 12 with `cranelift`), added to both
CI test commands and to the commands above, and 5 new doc tests (doc tests 25: the `let` form of
`evaluate`, the `compile_fail` of the one-statement form, the two owned methods and the crate-level
example). Checked on Windows with: the quick set (unit 94 + 1 ignored, conformance 6, differential 3,
evaluator 13, regressions 52, security 22, frontend 3, threads 11, concurrency 55, memory 29,
cross_port 1, owned 11), the Cranelift set with `J2R_CRANELIFT=1` (unit 99 + 1 ignored,
conformance 6, jit 18, differential 3, evaluator 13, regressions 52, security 22, frontend 3,
threads 11, concurrency 60, memory 30, cross_port 1, owned 12), the official suite 1,686 / 1,686 in default and `J2R_CRANELIFT=1` mode, doc tests 25 with and without
`cranelift`, `cargo fmt --check`, the clippy gate, rustdoc with `-D warnings` (default,
`--no-default-features`, `--features cranelift`, both), `cargo build` with default features,
without them and with `cranelift`.
