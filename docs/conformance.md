# Conformance

SPEC section 7: jsonata2rust must pass **every** case of the official JSONata test suite, in both
input kinds, with no skips, exclusions or expected failures.

## The suite

`tests/test-suite/` is a verbatim copy of `test/test-suite` of jsonata-js
(`groups/`, `datasets/`, `TESTSUITE.md`), jsonata **2.2.2** (checked against that checkout's
`package.json`; recorded in `tests/test-suite/VERSION`), with the upstream MIT licence added as
`tests/test-suite/LICENSE`. Contents: 102 groups, 1,291 case files,
**1,686 cases** (several files hold an array of cases), 28 datasets. Updating means copying the
directory again and editing `VERSION`.

One transformation happens at load time and not on disk: two case files
(`function-encodeUrl/case002.json`, `function-encodeUrlComponent/case002.json`) contain the JSON escape
for a lone UTF-16 surrogate, which a Rust `String` cannot hold. The runner rewrites such an escape so that
the **JSONata** string literal in `expr` carries the `\uD800` escape instead; the implementation under
test must then raise `D3140` itself.

## The runner (`tests/common/`)

Mirrors `jsonata/test/run-test-suite.js` and `TESTSUITE.md`:

| Aspect | Behaviour |
|---|---|
| discovery | every `groups/<group>/*.json`; a file holds one case or an array of cases; `.jsonata` files are expression files |
| expression | `expr`, or `expr-file` read from the group directory |
| input | `data` (any JSON incl. `null`) wins; else `dataset: null` = undefined input; else `datasets/<name>.json` |
| `bindings` | passed to the adapter as a JSON object |
| `timelimit` + `depth` | passed together (as the JS runner only applies them together); per-case wall-clock budget `2 x timelimit + 2 s`, otherwise 10 s (`J2R_CASE_TIMEOUT_MS`) |
| outcome checks | order as in JS: `undefinedResult`, `result`, `error`, `code`; no expectation = failure |
| `result` | deep equality as chai's `deep.equal` on parsed JSON: key order irrelevant, array order significant, numbers compared as doubles, no coercion |
| errors | the error **code** must match (compile-time or run-time). `error` objects: `code` always; `token` / `message` only for adapters that declare exact messages (`Adapter::reports_exact_messages`, true for jsonata2rust). Other `error` keys (`function`, `category`, `value`, `position`) are not compared by anyone |
| robustness | each case runs in its own 256 MB-stack thread: `catch_unwind` turns a panic into a failure, a hung case fails after its budget |

`Adapter` (`tests/common/adapter.rs`): `name()`, `eval_case(expr, data, bindings, opts) -> Outcome`
with `Outcome::{Result(json text) | Undefined | Error{code, token, message} | Unsupported | Panic}`.
Any implementation can be scored by writing one.

Output of a run: a text table (totals, per-group counts for groups with failures, optional list of failing ids) and
machine-readable JSON in `target/conformance/<adapter>.json` (`passed`, `failed`, `by_status`, per-group counts,
`failing_cases` with status and detail).

**Process isolation** (`tests/common/isolate.rs`) for third-party crates: the test binary re-executes itself as a child
that streams one result line per case. If the child dies (abort, stack overflow) the in-flight case is recorded as
`crash` and a new child resumes after it; a case that times out also ends its child (the hung worker thread is reaped).

## Running

    # the runner's own self-tests only: without `conformance-tests` the official suite is NOT run
    cargo test --test conformance
    # the official suite against jsonata2rust: every case, Document and serde_json::Value input
    cargo test --features conformance-tests --test conformance --release
    J2R_CRANELIFT=1 cargo test --features conformance-tests,cranelift --test conformance --release   # every expression with Cranelift
    J2R_FILTER=function-sort cargo test --features conformance-tests --test conformance --release   # subset by id substring
    cargo test --features conformance-tests --test cross_port                # byte-identical fixture output vs the reference

    # score the two existing crates (SPEC 8.1 "conformance context")
    cargo test --release --test crates_conformance -- --adapter all --list-failures
    cargo test --release --test crates_conformance -- --adapter jsonata-core --filter function-sort

`conformance-tests` is a test switch, not a user feature: it compiles this crate's adapter into the runner (and into the
benchmark harness) and adds no API. The adapter (`tests/common/adapters/ours.rs`) is
written against the SPEC section 4 API and lists the few assumptions it makes beyond that sketch (undefined input,
undefined result, bindings from JSON, limits).
For every case it evaluates twice, once from a `Document` and once from a `serde_json::Value`, and a difference in the
serialised results after key-order normalisation (or in the error code) is a failure, which is the input-kind
parity requirement of SPEC section 7.

## Scores of the existing Rust crates (same runner, same suite)

Release build, `cargo test --release --test crates_conformance -- --adapter all`, on the machine described in
`benchmarks.md`. `jsonata-core` is pinned to **2.3.4** since 2026-12-19; the 2.2.14 row is kept as history.

| Crate (exact version) | Passed / 1,686 | Not passed | Notes |
|---|---|---|---|
| `jsonata-core` **2.3.4** (measured 2026-12-19) | **1,674** | 12: 11 wrong or missing error codes, 1 wrong result | 0 panics, 0 timeouts, 0 crashes |
| `jsonata` 0.0.0 (2026-11-14; johanventer/jsonata-rust, API: `JsonAta::new(expr, &arena)`, `evaluate(Some(json_text))`) | **767** (767-769 over six runs) | 919: 780 wrong result / missing error, 139 panics | 0 timeouts, 0 process crashes. Output is not deterministic from run to run (hash-ordered objects; `wildcards/case006` and one other case flip), hence the range |
| `jsonata-core` 2.2.14 (2026-11-14; txjmb/jsonata-core, API: `Expression::compile(&str)`, `evaluate(&JValue)`) | **1,668** | 18: all wrong or missing error codes | 0 panics, 0 timeouts, 0 crashes |

Failing cases of `jsonata-core` 2.3.4: the expected-error cases `comments/case002`, `errors/case022 023 024`,
`function-signatures/case028`, `literals/case008`, `tail-recursion/case002 005 006` (`D1011`/`D1012` where the
reference runner expects `U1001`), `token-conversion/case002 003` (no coded error raised, or another code), and one
wrong result, `parent-operator/parent.json#2` (pairs nested as arrays instead of flattened). Raw:
`benches/results/2026-12-19/conformance/jsonata-core-2.3.4.json`.

Failing cases of `jsonata-core` 2.2.14 (2026-11-14; all are expected-error cases where the code differs or no coded error is raised):
`comments/case002`, `errors/case012 013 014 022 023 024`, `function-encodeUrl/case002`, `function-encodeUrlComponent/case002`,
`function-signatures/case028`, `literals/case008`, `parent-operator/errors.json#2 #3`, `tail-recursion/case002 005 006`,
`token-conversion/case002 003`.
For context only, with `J2R_LENIENT_CODES=1` (an expected error is satisfied by ANY raised error) `jsonata-core` scores 1,686 / 1,686,
matching its own README claim, and `jsonata` scores 877; so the 18 failures are about codes, not behaviour. The official figure
is the strict one above because SPEC section 7 requires matching error codes.

`jsonata` is the crate whose README calls itself incomplete; the failures are dominated by missing built-ins
(`$average`, `$join`, `$round`, `$map` variants, date/time, formatting, regex, sort, transform, parent operator, ...) and
panics on unimplemented features, caught per case by the runner.

Raw per-case results: `target/conformance/<adapter>.json`, copied to `benches/results/<date>/` by `scripts/run_baselines.ps1`
(or by hand). Committed: `benches/results/2026-12-20/conformance/ours.json` (jsonata2rust, 1,686 / 1,686, final tree),
`benches/results/2026-12-19/conformance/jsonata-core-2.3.4.json`, and the 2026-11-14 run under `benches/results/2026-11-14/`.

## Test and benchmark layout

| Path | What |
|---|---|
| `tests/test-suite/` | vendored official suite (unmodified) + `VERSION` |
| `tests/common/` | suite loader, adapter trait, deep equality, runner, report, process isolation, adapters |
| `tests/conformance.rs` | runner self-tests; official suite for jsonata2rust under `--features conformance-tests` |
| `tests/crates_conformance.rs` | scores `jsonata` and `jsonata-core` (custom `main`, child processes) |
| `tests/cross_port.rs` | (feature `conformance-tests`) byte-identical fixture output |
| `benches/comparison/` | SPEC 8.1 criterion benchmark; see `benchmarks.md` |
