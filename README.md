# jsonata2rust

[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/LICENSE)
[![Conformance: 1686/1686](https://img.shields.io/badge/JSONata%20suite-1686%2F1686-brightgreen.svg)](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/test-results.md)

**[JSONata](https://jsonata.org) for Rust: compiled to native closures, not interpreted.**

A JSONata expression is parsed, analysed and lowered **once** into a tree of Rust closures (and, optionally, hot
numeric loops into machine code through Cranelift). Evaluating the compiled `Expression` against many JSON inputs
then does no AST walking, no name lookup and no signature parsing, and with a reused `Scratch` it takes few or no
allocations from the system allocator.

> **Written by Claude.** This library, its tests, benchmarks and documentation were written by
> [Claude](https://claude.com/claude-code) (Anthropic's AI model, in Claude Code) under the direction of the project
> owner. Nothing here is hand-written by a human line by line. The official JSONata test suite is vendored unmodified.
> The parser (a line-by-line port of jsonata-js `parser.js`), the error-message catalogue, signature validation and
> the date/number picture-string code are Rust translations of the reference jsonata-js 2.x sources (MIT,
> © IBM Corp., see [LICENSE](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/LICENSE)); the value layer, analyser, IR, closure compiler and Cranelift kernels are
> original to this project. Treat it accordingly: the conformance, differential and security test results in
> [docs/test-results.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/test-results.md) are the evidence, and bug reports are welcome.

* **Conformant**: passes every case of the official JSONata test suite (jsonata 2.2.2, 102 groups, 1,686 cases) with
  no skips, for both input kinds, and also with the Cranelift option on. See [docs/test-results.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/test-results.md).
* **Fast on repeated evaluation**: about 8.5x faster than [`jsonata-core`](https://crates.io/crates/jsonata-core) 2.3.4
  (geometric mean over 31 benchmark cases), **about 12.5x with the opt-in Cranelift kernels**. See
  [Performance](#performance).
* **Two input kinds, one runtime**: bytes/text ingested into a `Document`, or a `serde_json::Value` you already hold,
  evaluated in place without ingest.
* **Thread friendly**: `Engine`, `Expression`, `Document` and `Bindings` are `Send + Sync`; each thread owns a cheap
  `Scratch`.
* **JSONata error codes and messages**: the reference implementation's codes and message texts (checked by the
  official suite); positions are character offsets and may differ from jsonata-js in some cases.
* **Resource limits** for depth, time, sequence length and arena memory, and a preset for untrusted expressions
  (`CompileOptions::untrusted()`, see [Untrusted expressions](#untrusted-expressions)).
* No JavaScript engine and no date/time crate: the built-ins are implemented in Rust (several translated from
  jsonata-js).

## Install

```toml
[dependencies]
jsonata2rust = "0.1"
serde_json = "1"   # only if you use serde_json inputs/bindings
```

Minimum supported Rust version: **1.85**. The optional `cranelift` feature needs Rust **1.97** (the MSRV of the
Cranelift crates).

## Quick start

```rust
use jsonata2rust::{Engine, Scratch};

let engine = Engine::new();                                          // once per process
let expr = engine.compile("$sum(orders.(price * qty))")?;            // once per expression
let mut scratch = Scratch::new();                                    // once per thread, reused

// Input kind 1: JSON text or bytes -> Document
let doc = engine.parse_json(r#"{"orders":[{"price":2.5,"qty":4},{"price":1,"qty":3}]}"#)?;
let out = expr.evaluate(&doc, &mut scratch)?;
assert_eq!(out.to_json_string()?, "13");

// Input kind 2: a serde_json::Value you already have (evaluated in place, no ingest)
let json = serde_json::json!({"orders": [{"price": 2.5, "qty": 4}]});
let out = expr.evaluate_serde(&json, &mut scratch)?;
assert_eq!(out.as_f64(), Some(10.0));
```

The result `Value<'_>` **borrows the expression, the input and the scratch**. The expression owns the constants
(string literals, compiled regexes) and the compiled code that function values point to, and a result may point
straight into them; together with results that point into the input and the scratch arena, that is what lets
steady-state evaluation run with few or no system allocations (zero for field access, paths and filters, a handful
for most built-in calls; see `tests/memory.rs`), with lifetimes the borrow checker enforces instead of an `unsafe`
contract for the caller. Serialise the result
(`to_json_string`, `write_json(&mut impl Write)`) or convert it (`to_serde`, or `serde::Serialize`) before the next
evaluation on that scratch; the borrow checker enforces this. `Value::Undefined` is JSONata's `undefined`.

Repeated and concurrent evaluation is not affected: the expression is borrowed shared, so one compiled expression
serves any number of evaluations and threads at once, each with its own scratch; only the scratch is borrowed
exclusively. Keep the expression in a variable, though: `engine.compile("...")?.evaluate(&doc, &mut scratch)?` in one
statement drops the expression at the end of the statement while its result still borrows it (`E0716`, "temporary
value dropped while borrowed"), and a function that compiles an expression itself cannot return the `Value`. For
those cases use a method whose result borrows nothing:

* `expr.evaluate_owned(&doc, &mut scratch)` and `expr.evaluate_serde_owned(&json, &mut scratch)` return
  `Result<Option<serde_json::Value>>` (`None` = `undefined`), converted like `to_serde`;
* `expr.evaluate_to_writer(&doc, &mut scratch, &mut writer, JsonOptions::default())` evaluates and streams the JSON
  text in one call;
* for a one-off, `expr.evaluate_json(&str) -> Result<String>`.

```rust
use jsonata2rust::{error::Result, Document, Engine, Scratch};

fn total(engine: &Engine, doc: &Document, scratch: &mut Scratch) -> Result<Option<serde_json::Value>> {
    engine.compile("$sum(items.price)")?.evaluate_owned(doc, scratch) // owned: may outlive the expression
}
```

Runnable versions: `cargo run --example quickstart | bindings | custom_function | threads | batch | explain`.
`batch` is a small console tool: one expression over many JSON inputs (files, NDJSON, stdin), see the header of
`examples/batch.rs`.

### Which input kind?

| | `Document` (`engine.parse_json`) | `serde_json::Value` (`evaluate_serde`) |
|---|---|---|
| input arrives as | bytes / text | a value you already hold |
| ingest cost | once per document (interned keys, shared object shapes) | none |
| field reads | inline-cached by object shape (fastest) | map lookup per read |
| best when | the document is evaluated by several expressions, or scanned heavily | the expression reads a small part of a large input |
| memory | about 3 to 4.5x the JSON text (arena capacity); about 2.7x after `Document::shrink_to_fit()`, see [memory](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/memory-and-threads.md) | what `serde_json` already uses (about 11x the text) |
| key order of input objects | document order | the order of your `serde_json::Map` (sorted unless `serde_json/preserve_order` is on) |

## When to use this library instead of a true interpreter

A *true interpreter* (the reference [`jsonata`](https://www.npmjs.com/package/jsonata) for JavaScript,
[JSONata4Java](https://github.com/IBM/JSONata4Java), the `jsonata` and `jsonata-core` crates) walks the expression
tree, or a bytecode of it, again on every evaluation. jsonata2rust does that work once, at compile time.

**Use jsonata2rust when**

* **an expression is evaluated many times**: per request, per message, per record, over a stream or a batch. The
  gain is per evaluation, so it grows with reuse; compile cost is paid once.
* **latency or allocation matters**: a reused `Scratch` keeps steady-state evaluation at few or no system
  allocations, with no garbage and no GC pauses. Result values borrow the scratch (and the expression's constants)
  instead of being copied out; `evaluate_owned` copies a result out when it has to outlive them.
* **you need strict JSONata semantics in Rust**: all 1,686 official test cases pass, with the reference
  implementation's error codes and messages. On the same runner the other Rust crates pass 767 (`jsonata` 0.0.0)
  and 1,674 (`jsonata-core` 2.3.4).
* **expressions come from a trusted configuration** and are compiled at start-up or on change. Expressions from
  users can be run too, with limits; read [Untrusted expressions](#untrusted-expressions) first.
* **you share compiled expressions across threads**: `Expression` is `Send + Sync`.

**Use an interpreter (or another approach) when**

* **each expression runs once or a few times**: compiling costs more than a tree walk of a small expression, and
  the analysis, closure generation and (with the option) code generation are pure overhead.
* **you need the expression text to stay opaque and tiny in memory**: a compiled `Expression` is larger than its
  source (about 27 bytes per source byte).
* **you need asynchronous evaluation or `async` native functions**: native functions here are synchronous.
* **your host is not Rust**: use the sibling implementation for your runtime (table below).

## How it works

The pipeline, in the order a call goes through it (details in [docs/design.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/design.md)):

```
expression text
  -> lexer + parser          Pratt parser ported from jsonata-js, JSONata 2.x grammar, exact S0xxx error codes
  -> optimizer               constant folding, structural simplification
  -> analyser                name resolution, scopes, frame layout, purity, "which paths need tuples"
  -> IR                      a small typed tree (ir::Node, Kind::*), the contract between front end and back end
  -> closure compiler        every node becomes a Box<dyn Fn(&mut Ctx, Value, Frame) -> Result<Value>>
  -> [optional] Cranelift    hot numeric loops over the same IR become machine code kernels
  -> Expression              immutable, Send + Sync, evaluated many times
```

The ideas that make evaluation cheap:

* **Compile to closures.** Each IR node is lowered to a Rust closure that already holds everything it needs
  (resolved variable slots, interned field names, built-in function pointers with their signatures parsed). Running
  the expression is calling the root closure. There is no dispatch on node kind at run time.
* **A 16-byte `Copy` value and a bump arena.** `Value<'a>` is a small tagged enum (numbers, bools and borrowed
  pointers); every string, array and object a run creates lives in a per-evaluation bump arena owned by the
  `Scratch`. Resetting the scratch frees everything at once, and results are returned by borrowing (from the
  scratch, the input and the expression's constants; `evaluate_owned` returns an owned copy). Accumulators
  built with `&`, `$append` or `[$acc, x]` extend the last arena buffer in place, so they grow in linear, not
  quadratic, memory.
* **Interned keys, object shapes and inline caches.** Object keys are interned; objects with the same key sequence
  share a *shape*. A field read such as `price` caches `(shape id, slot)` in the closure, so after the first object
  of a given shape it is one comparison and one load. A `Document` is ingested into this representation once;
  `serde_json` input is read in place through a foreign-value path.
* **Fusion of common patterns.** Aggregates and filters over plain field chains (`$sum(a.b.c)`, `$count(x[p > 5])`,
  `$map` / `$filter` / `$reduce` with a lambda literal), group-by with aggregates, order-by with plain keys,
  fixed-key object constructors and binary operators over variables or fields run in a single loop with no
  intermediate sequences. Each fused form falls back to the generic code on anything unusual.
* **Tail calls on a trampoline.** A tail call records its callee and arguments in a pending slot and returns; the
  trampoline runs it, so tail-recursive lambdas use constant native stack and no arena memory per iteration.
  Non-tail recursion is checked against the thread's real stack bounds and fails with `D1011` before it can
  overflow.
* **Limits compiled in only when set.** Depth, time and arena guards add code only to expressions compiled with
  `Limits`; unguarded expressions pay nothing for them.
* **Correctness by construction.** A *reference* compiler (no fused paths, no operand fusion) shares the IR with the
  fast one, and `tests/differential.rs` evaluates about 810 expressions over 33 inputs with both and requires
  identical results and error codes (26,730 comparisons; the test prints the exact count). The official suite
  runs through both input kinds.

### Optional: Cranelift kernels

```rust
use jsonata2rust::{CompileOptions, Engine};

let engine = Engine::new();
let opts = CompileOptions::default().with_cranelift(true);   // feature `cranelift`; ignored without it
let expr = engine.compile_with("$sum(items.(price * qty))", opts)?;
println!("{}", expr.explain());                              // lists the compiled kernels
```

With the `cranelift` cargo feature and `CompileOptions::with_cranelift(true)`, loops that the closure compiler
already fused are additionally compiled to machine code through [Cranelift](https://cranelift.dev/): aggregates over
field chains (`$sum(a.b.c)`, `$sum(a.b.(c * d))`), counting filters (`$count(x[price > 50 and qty < 5])`) and the
lambda bodies of `$map` / `$filter` / `$reduce` over numbers and fields. Kernels never allocate, write only
caller-provided buffers and their inline caches, and report a *deopt* on anything unusual (foreign `serde_json`
nodes, array-valued fields, non-finite numbers, type errors); the existing Rust code for the same site then reruns,
so **results and error codes are those of the closure path**. The option is not used when depth, time or arena
`Limits` are configured, and `CompileOptions::untrusted()` leaves it off. Generated code is checked against the
object layout at start-up (a layout probe, x86_64 and aarch64 little-endian only); if the layout ever differs, or
the host refuses executable memory, the JIT turns itself off and `explain()` says why. The kernels have been run on
Windows x86_64, Linux x86_64 (glibc and musl), Linux aarch64 under QEMU emulation and macOS arm64 (a GitHub-hosted
runner); see [Tested platforms](#tested-platforms).

It helps numeric loops (`hof/reduce` 7.7x, `hof/filter-count` 7.6x, `orders/aggregate` 5.7x, `large/filter` 4.2x
faster than the closures in the final run) and does nothing for paths, sorts, groups, strings and regular
expressions. **Compile time rises**, by about 0.4 to 1.5 ms per expression with kernels. The table was measured on
2026-12-19 on an earlier tree (median of 41 compiles,
`cargo run --release --features cranelift --example compile_time`); since then the heap a JIT expression keeps fell
from about 176 KB to about 8.9 KB (the Cranelift code-generation contexts are dropped after compilation), and since
2026-12-21 all kernels of an expression are finalized together and share executable pages (the family fixture: 6
pages for 38 kernels instead of one page each):

| expression | closures | + Cranelift | evaluation saved |
|---|---|---|---|
| `$sum(items.price)` | 25 us | 597 us | 12 us per evaluation (break-even after about 50) |
| `$count(items[price > 50 and qty < 5])` | 15 us | 886 us | 33 us (about 30) |
| `$reduce(n, function($a, $b){ $a + $b })` | 10 us | 431 us | 190 us (about 2) |
| `$sum(Account.Order.Product.(Price * Quantity))` | 15 us | 1.46 ms | 20 us (about 70) |
| the 200-sub-expression family fixture | 1.5 ms | 18.5 ms | 1.6 us (about 10,000) |

So enable it for trusted expressions that run thousands of times and contain numeric loops over large inputs;
leave it off for short-lived or tiny expressions, where it only adds start-up cost, and for standalone binaries that
must not generate code at all (the feature is off by default, and without it the crate contains no code generator).

## Performance

The design target is repeated evaluation of an already compiled expression. Figures below are evaluation only, on
an already parsed input (`Document`), one laptop (11th-gen Core i7, Windows 11), 31 cases, run of
**2026-12-21** on the current tree (`J2R_MS=500`, raw data `benches/results/2026-12-21/ratio/final-after-kernel-500ms.json`);
each timing interleaves the implementations and was checked to give the same answer first. Full tables, the method
and its caveats: [docs/benchmarks.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/benchmarks.md) (section "Run 2026-12-21, after the single-pass path kernel") and
[docs/perf-log.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/perf-log.md) (every optimisation with its measured before / after).

| geometric mean over 31 cases, `jsonata-core` time / ours | jsonata2rust | jsonata2rust + Cranelift |
|---|---|---|
| [`jsonata-core`](https://crates.io/crates/jsonata-core) 2.3.4 (Rust, bytecode VM), all 31 cases | **8.55x** faster | **12.52x** faster |
| the family fixture `family/analytical` | 10.4x | 12.7x |
| the reduced family fixture `family/analytical-reduced` | 13.3x | 13.6x |

* jsonata2rust is faster than `jsonata-core` on all 31 cases, from 2.5x to 45x with closures and up to 86x with
  Cranelift (`hof/filter-count`). The case near 2x is dominated by work outside our control (the `regex` crate for
  `regex/replace`); the sub-microsecond cases (`orders/field`, `large/index`) are dominated by fixed per-call costs.
* The hardening changes of 2026-12-19 / 20 (stack, limit and memory checks) had cost up to 8% on call-heavy and
  sub-microsecond cases; the seventh entry of `docs/perf-log.md` removed that (every case now within 3% of the tree
  before those changes or faster, measured in one
  binary) and made plain field paths faster (`orders/path` 2.4x). Against the previous published run (2026-12-20:
  6.97x closures, 10.65x Cranelift) compare ratios, not times: the laptop's absolute speed differs between days.
* The ninth entry of `docs/perf-log.md` added a single-pass kernel for plain field paths (`a.b.c`, `a.b[x > 1].c`,
  `a[0].b`: no per-step sequences), a direct read for a lone field name, an inline `$contains` and a cheaper
  per-evaluation setup. Measured in one binary against the tree before it: 0.89x of the previous time (geometric
  mean, closures), `orders/predicate` 0.61x, `string/contains` 0.54x, `regex/test` 0.62x, `orders/field` 0.78x,
  `large/index` 0.76x, `orders/path` 0.84x; no case slower by more than 2%.
* **Java port** (jsonata-jvm-compiler 1.0.7-SNAPSHOT, current source, JIT-compiled Java), **measured 2026-12-21 on
  the final tree** (three runs, medians): geometric mean of Java time / ours **1.37x** (closures) and **2.04x**
  (Cranelift) with Java's median timings, 1.08x / 1.61x with its minimum timings; faster than Java on 20 of 31
  cases (22 with Cranelift). So the two are **about equal** with closures: ahead on group-by, sorting, paths and
  predicates, regex, `$reduce`, `string/length` and (with Cranelift) every numeric loop; behind on single field and
  index reads (`orders/field` 107 vs 48 ns, `large/index` 176 vs 74 ns), `string/contains` (126 vs 60 us),
  `orders/map-filter`, tail recursion, `transform/update`, and on the family fixture (15.1 vs 9.5 us; 13.0 us with
  Cranelift; Java's figure for it swings by up to 1.5x between sessions). The Java figures come from a different
  harness, see `docs/benchmarks.md`, section "Java port, re-run 2026-12-21". That run predates the ninth perf-log
  entry, which made `orders/field` (to about 83 ns), `large/index` (about 140 ns) and `string/contains` (about 70 us)
  faster; Java was not re-run after it.
* Memory: steady-state evaluation reuses the scratch with no growth, and 19 of the 24 expressions of the
  steady-state memory test make no system allocation at all per evaluation; see
  [docs/memory-and-threads.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/memory-and-threads.md). The `jsonata` 0.0.0 crate retains its whole evaluation
  arena (about 75 MB per evaluation of a 0.5 MB input).

Reproduce: `J2R_MS=500 cargo run --release --features cranelift --example ratio -- --both` (jsonata2rust, with
Cranelift, `jsonata-core`), `cargo bench --bench comparison` (criterion, the other Rust crates).

## Test results

As of **2026-12-23**, Windows 11 x86_64, rustc 1.97.1, release profile; the same counts in default mode and in
Cranelift mode (`--features cranelift`, `J2R_CRANELIFT=1`) unless stated:

| suite | result |
|---|---|
| official JSONata test suite 2.2.2 (102 groups, 1,686 cases), `Document` and `serde_json` input | **1,686 / 1,686**, in default mode and with every expression compiled with Cranelift |
| same suite, other Rust crates (same runner) | `jsonata-core` 2.3.4: 1,674; `jsonata` 0.0.0: 767 |
| `differential`: fused paths vs the reference closure compiler | pass (3 tests, 26,730 expression / input comparisons) |
| `jit`: Cranelift kernels vs closures vs reference, incl. deopt cases (feature `cranelift`) | pass (18 tests) |
| `regressions` (panics, engine mixing, arity, regex translation, deep inputs, limits), `security` (hostile expressions and inputs), `memory` (allocation counts, footprints, linear growth) | pass (52, 22, 30 tests; `memory` has 29 without `cranelift`) |
| `concurrency`: the thread-safety requirements of [docs/thread-safety.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/thread-safety.md) (concurrent compile and evaluation, isolation, limits, drops, non-blocking) | pass (60 tests; 55 without `cranelift`) |
| unit, evaluator, front end, threads, cross-port, doc tests | pass (99 + 1 ignored unit tests, 94 + 1 without `cranelift`; 13; 3; 11; 1; 20) |

The page [docs/test-results.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/test-results.md) lists every suite with its counts and the exact commands.
**The official suite needs the `conformance-tests` feature**: `cargo test --release --features conformance-tests --test conformance`. A plain
`cargo test` builds the conformance target without it and runs only the runner's self-tests (and prints "official JSONata suite
SKIPPED"), so it does not check conformance.

### Tested platforms

The results in this README were produced on **Windows 11 x86_64** (MSVC toolchain). The CI workflow
(`.github/workflows/ci.yml`) runs on GitHub-hosted runners; on 2026-12-21 its jobs were also run locally in Linux
containers (Podman):

| platform | tested |
|---|---|
| Windows 11 x86_64 (MSVC) | every suite, official suite 1,686 / 1,686 with and without Cranelift; on GitHub (`windows-latest`) the `test` and `cranelift` jobs pass |
| Linux x86_64, glibc | every CI job passes on GitHub (`ubuntu-latest`): tests, Cranelift tests, doc tests, fmt, clippy, rustdoc, MSRV 1.85 / 1.97, Miri, `cargo-deny`; also run in a local container, same counts as on Windows |
| Linux x86_64, musl | build; the Cranelift test set; official suite 1,686 / 1,686 with and without Cranelift (local container) |
| Linux aarch64, glibc, **under QEMU emulation** | build; the Cranelift test set (unit, jit, memory, threads, differential, regressions, security, ...); official suite 1,686 / 1,686 with and without Cranelift (the aarch64 kernels run; local container) |
| macOS arm64 (GitHub-hosted `macos-latest`) | both jobs of the `macOS` workflow passed: the default test set and the Cranelift test set (official suite with `J2R_CRANELIFT=1`, jit, native-stack guard tests); hosted macOS runners are sometimes unavailable, so these jobs are a separate workflow |
| macOS x86_64, Windows on ARM, Android, the BSDs | **not tested** |

Details, commands and limits:
[docs/test-results.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/test-results.md#tested-platforms).

## Bindings

Variables the expression does not define itself are supplied per evaluation.

```rust
let expr = engine.compile("$sum(items.price) * (1 + $vat)")?;
let mut b = expr.bindings();
b.set("vat", &serde_json::json!(0.25))?;            // JSON value, copied once, read in place
let out = expr.evaluate_with(&doc, &b, &mut scratch)?;
```

`Bindings::set_function` binds a native function value per evaluation. A binding may shadow a built-in; a leading
`$` in the name is accepted. `evaluate_with_opt` / `evaluate_serde_with_opt` take an optional input and return an
optional result (`None` = undefined).

## Native functions

```rust
use jsonata2rust::{error::Result, Ctx, Value};

fn triple<'a>(_ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(args.first().and_then(|v| v.as_f64()).map_or(Value::Undefined, |n| Value::Number(n * 3.0)))
}

engine.register_function("triple", "<n:n>", triple)?;   // before compiling expressions that call it
let expr = engine.compile("$triple(a) + 1")?;
```

The signature (`"<n:n>"`, JSONata syntax; `""` = none) is validated like a built-in's, with the usual
`T0410`/`T0412` errors. Values you return are allocated in `ctx.arena` (objects with `ctx.object_from_pairs`) and
live until the scratch is reset; returning an object of another `Engine` fails with `D1040`. **A registration is
leaked by design** (it must be `'static`): about 150 bytes without a signature and about 8.6 KiB with one;
registering the same function, name and signature again is free. Register at start-up, not per request. Details in
[docs/memory-and-threads.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/memory-and-threads.md).

## Error handling

Everything returns `jsonata2rust::error::Result<T>` = `Result<T, Box<JsonataError>>`. The error carries the
reference implementation's `code`, a `position` (characters into the expression; bytes into the JSON input for
`J0001`; 0 when unknown), the offending `token` and the message text.

```rust
let err = engine.compile("1 +").map(|_| ()).unwrap_err();
assert_eq!(err.code, "S0207");
```

Compile-time errors come from `compile`, run-time errors from `evaluate*`. Codes you will meet besides the
reference's syntax (`S0xxx`), type (`T0xxx` to `T2xxx`) and dynamic (`D1xxx` to `D3xxx`) errors:

| code | meaning |
|---|---|
| `D1011` | depth: `max_depth` reached, non-tail recursion deeper than 2,800 calls or less than 160 KiB of native stack left, values nested too deeply, `$eval` nested more than 256 deep |
| `D1012` | `timeout_ms` reached |
| `D1014` | arena memory: `max_arena_bytes` reached (or the hard cap of 4 GiB on 64-bit when no limit is set) |
| `D1015` | a result would exceed a size cap: a built-in's string result above 512 MiB (`MAX_STRING_BYTES`), a date/time picture width above 1e6, a capped serialisation (`JsonOptions::max_bytes`, `to_json_string_limited`) |
| `D1016` | `$formatInteger` Roman numeral of a number of 1e7 or more |
| `D1017` | a picture string longer than 4 KiB (`$formatNumber`, `$formatInteger`, `$parseInteger`, `$fromMillis`, `$toMillis`, `$now`) |
| `D1040` | a `Document` or a native's object from another `Engine` |
| `D2014` | a range `a..b` longer than 1e7 items (fixed, as in the reference) |
| `D2015` | a range or `$append` result longer than `max_sequence` |
| `D3120` | `$eval`: syntax error, or text longer than `max_eval_source_bytes` (default 1 MiB) |
| `S0218` | expression nested deeper than 400 levels or than the thread's stack allows |
| `S0219` | expression text longer than `CompileOptions::max_source_bytes` |
| `J0001` | invalid JSON, invalid UTF-8 or nesting deeper than 256 levels in `parse_json` |

`D1014`, `D1015`, `D1016`, `D1017`, `D1040`, `S0218` and `S0219` do not exist in jsonata-js (they replace an
unbounded allocation, a stack overflow or a JavaScript `RangeError` there); all others are the reference's codes.
Panics are not part of the contract: an input that panics is a bug, please report it.

## Limits

```rust
use jsonata2rust::{CompileOptions, Limits};

let limits = Limits::new().with_max_depth(200).with_timeout_ms(500).with_max_sequence(100_000);
let expr = engine.compile_with("$sum([1..100])", CompileOptions::default().with_limits(limits))?;

// a preset for expressions from untrusted sources (see below)
let expr = engine.compile_with("$sum([1..100])", CompileOptions::untrusted())?;
```

`Limits` and `CompileOptions` are `#[non_exhaustive]`: build them with `Limits::new()` / `Limits::untrusted()` /
`CompileOptions::default()` / `CompileOptions::untrusted()` and the `with_*` methods.

| limit | where it is checked | error |
|---|---|---|
| `max_depth` (nesting of evaluation, jsonata's `stack`) | before and after every plan node | `D1011` |
| `timeout_ms` (wall clock, jsonata's `timeout`) | before and after every plan node, inside long built-in loops (`$match`, `$split`, `$replace`, `$distinct`) and long value walks | `D1012` |
| `max_arena_bytes` (memory this evaluation allocates) | before and after every plan node, at every lambda call, before large single allocations, and by the arena itself (it refuses to grow past the limit); also counts `$distinct`, group-by and sort temporaries | `D1014` |
| `max_sequence` (length of a range `a..b` or an `$append` result) | before the range or array is built | `D2015` (a range above 1e7 always fails with `D2014`) |
| `max_eval_source_bytes` (text passed to `$eval`; 0 = 1 MiB) | before `$eval` compiles | `D3120` |
| `hard_arena_bytes` (cap when `max_arena_bytes` is not set; 0 = 4 GiB on 64-bit) | by the arena | `D1014` |
| `CompileOptions::max_source_bytes` (expression text) | before parsing | `S0219` |
| non-tail lambda recursion: 2,800 calls, or less than 160 KiB of native stack left | fixed, always on | `D1011` |
| JSON nesting depth: 256 | `parse_json` | `J0001` |

Setting `max_depth`, `timeout_ms` or `max_arena_bytes` compiles a guard around every plan node and also turns off the
AST optimizer, the fused fast paths and the Cranelift kernels for that expression (they would skip guards), so a
limited expression runs slower than an unlimited one. `max_sequence`, `max_eval_source_bytes`, `hard_arena_bytes`
and `max_source_bytes` do not turn on the guards. The `D1014` for an allocation that crosses the limit inside one
step comes from catching the arena's allocation panic, so it needs `panic = "unwind"` (the default); with
`panic = "abort"` the process aborts there instead.

**Native stack**: non-tail recursion in JSONata uses about 3.5 KB of native stack per call level (about 580 levels fit
a 2 MiB thread). Before each call and
at nesting constructs, the evaluator compares the stack pointer with the thread's stack bounds (queried from the OS
on Windows, Linux, Android and macOS, and on FreeBSD, DragonFly and NetBSD, where that code has not been compiled
yet) and raises `D1011` when less than 160 KiB remain, so a small thread fails cleanly instead of aborting. Where
the bounds cannot be queried, the guard assumes 1 MiB below the point of the first evaluation on the thread:
evaluate there on threads with at least 1 MiB + 160 KiB free (2 MiB, the Rust default for spawned threads, is
recommended everywhere), or declare the stack with the `unsafe fn set_thread_stack_bounds`. Tail-recursive
functions run on a trampoline and use neither native stack nor arena memory per iteration.

## Untrusted expressions

Treat a JSONata expression as code: it is Turing-complete, and the defaults are "no limits". If expressions (or
inputs) come from users:

* Compile with `CompileOptions::untrusted()` (1 s timeout, depth 1,000, 64 MiB arena, ranges of at most 1,000,000
  items, `$eval` text of at most 64 KiB, expression text of at most 64 KiB, no Cranelift), or with `Limits::untrusted()`
  plus your own values. Compile once and cache the `Expression` by text.
* Cap the input size before `parse_json` / `evaluate_serde`: the arena limit does not count the `Document` or your
  `serde_json` tree.
* Use one `Engine` per tenant or trust domain (shapes, interned keys, registered natives and the `$eval` cache are
  engine-wide), and replace it when `Engine::stats().shapes_full` is set.
* Bound serialised results: `Expression::evaluate_to_writer` with `JsonOptions::default().with_max_bytes(n)`, or
  `Value::to_json_string_limited(n)` (`D1015` past the cap); a result that shares sub-values can serialise to far
  more text than it occupies.
* Evaluate on threads with at least 2 MiB of stack, keep `panic = "unwind"`, and treat `JsonataError::message` as
  tenant data (log `code` and `position`).
* For a hard memory or CPU bound that does not depend on this library's checks, run untrusted evaluations in a
  worker process with an OS limit. Limits are checked by the evaluator, so a host native function or an allocation
  outside the arena (the system heap is used for a few temporaries, which are counted against the limit) is
  bounded only as precisely as those checks.

The threat model, what is and is not treated as a vulnerability, and how to report one are in
[SECURITY.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/SECURITY.md).

## Thread safety

| type | `Send` | `Sync` | usage |
|---|---|---|---|
| `Engine` | yes | yes | one per process/tenant; cheap `Clone` (an `Arc`); compile, ingest and `register_function` from any thread |
| `Expression` | yes | yes | compile once, share by `&`/`Arc`, evaluate from many threads at once |
| `Document` | yes | yes | immutable; evaluated by many expressions and threads at once |
| `Bindings` | yes | yes | share by reference |
| `Value` (a result) | yes | yes | borrows the expression, the input and the `Scratch`; may be read by several threads while they stay borrowed |
| `Scratch` | yes | **no** | one per worker thread, reused; may be moved between threads |
| `Ctx` (inside a native) | **no** | **no** | stays on the thread of its evaluation |

What concurrent use guarantees, each point checked by a test of `tests/concurrency.rs`:

* results equal single-threaded results (also the whole differential corpus on 8 threads, both input kinds, the
  reference compiler and the Cranelift kernels with deopts on some threads);
* nothing leaks between evaluations: bindings, variables (also through `$eval`), `$now()` / `$millis()` (one value per
  evaluation), the `$random` stream, limit state;
* a limit, an error or a panic in a registered native affects only its own evaluation;
* **non-blocking**: no lock is held while a registered native, `$eval`'d code or a regex callback runs, or across an
  evaluation step, so a thread blocked inside a native or in a long evaluation does not delay other threads' compile,
  ingest, evaluation (of the same `Expression` too), `$eval`, regex built-ins or `register_function`; a native may
  re-enter the engine;
* expressions, documents and engines may be dropped on any thread while other threads evaluate.

Shared mutable state is internally synchronised: the engine's interner, shape table, native registry and `$eval`
cache, a process-wide table of registered functions' signatures and the list of live engines; per-thread caches
(shape transitions, stack bounds, `$toMillis` pictures) are pure caches; inline caches race benignly. The contract,
every lock with what it protects and how long it is held, the requirements and the test matrix are in
[docs/thread-safety.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/thread-safety.md).
`tests/threads.rs` adds stress (16 threads x thousands of iterations, golden comparison, deadlock watchdog) and was
run under Miri in reduced form, see
[docs/memory-and-threads.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/memory-and-threads.md).

Documents and expressions used together must come from the same `Engine` (otherwise `D1040`).

**Memory over time.** A `Scratch` keeps the arena capacity its evaluations need; after an outlier evaluation it
gives the extra capacity back on its own within 16 ordinary evaluations. `Scratch::with_retain_limit(bytes)` bounds
what it keeps, `Scratch::shrink_to(bytes)` releases it at once. `Document::shrink_to_fit()` compacts a long-lived
document (about 2.7x instead of 3.4x the text, at the cost of a copy). `Engine::stats()` reports the size of the
engine's shape and key tables, which are capped.

## Cargo features

| feature | default | effect |
|---|---|---|
| `serde_json` | yes | `evaluate_serde*`, `evaluate_owned` (owned results), `Bindings::set`, `Value::to_serde`, `serde::Serialize for Value` |
| `cranelift` | no | the `CompileOptions::with_cranelift(true)` kernels (Rust 1.97+); without it the option is accepted and ignored |
| `conformance-tests` | no | a test switch, not for users: enables this crate's adapter in the conformance runner and benchmark harness (`cargo test --features conformance-tests --test conformance` runs the official suite); adds no API |

## Safety

The crate uses `unsafe` for lifetimes the borrow checker cannot express (self-referential documents, constants owned
by a compiled expression, records in an evaluation arena, in-place extension of the last arena buffer), for
`Send`/`Sync` of types holding such pointers, for the OS stack-bounds queries and, with the `cranelift` feature, for
calling generated code. Every site has a `// SAFETY:` comment; the complete inventory with the invariant of each site
is in [docs/value-layer.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/value-layer.md), section 6. The crate root denies `unsafe_op_in_unsafe_fn` and
warns on undocumented unsafe blocks, and the CI clippy job fails on one. The CI Miri job runs the runtime unit tests
(document ingest, shapes, values, the arena including its in-place extension) and the thread tests; the pending
tail calls and the JIT are not under Miri (the JIT cannot be: generated code).

## Documentation

[docs/index.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/index.md) lists all documents: design, value layer, front end, conformance, test results,
benchmarks, memory and threads, performance log, decisions. API docs: `cargo doc --no-deps --open`.

## Sibling implementations

The same parse → optimise → translate/compile pipeline exists for four host runtimes, by the same author:

| Runtime | Project | What it compiles to | Speedup vs. that runtime's reference |
|---|---|---|---|
| JVM | **jsonata-jvm-compiler** (Java 21) — [docs](https://vlad-public-code.github.io/org.json-kula.jsonata-jvm-compiler/) · [Maven Central](https://mvnrepository.com/artifact/io.github.vlad-public-code/jsonata-jvm-compiler) · [source](https://github.com/vlad-public-code/org.json-kula.jsonata-jvm-compiler) | Java source, compiled in-memory by `javac` | ~56× vs [JSONata4Java](https://github.com/IBM/JSONata4Java) |
| JavaScript | **jsonata2js** — [docs](https://vlad-public-code.github.io/org.json-kula.jsonata2js/) · [npm](https://www.npmjs.com/package/jsonata2js) · [source](https://github.com/vlad-public-code/org.json-kula.jsonata2js) | a JS function, loaded with `new Function` | ~60× vs [`jsonata`](https://www.npmjs.com/package/jsonata) |
| Python | **jsonata2py** — [docs](https://vlad-public-code.github.io/org.json-kula.jsonata2py/) · [PyPI](https://pypi.org/project/jsonata2py/) · [source](https://github.com/vlad-public-code/org.json-kula.jsonata2py) | Python source, compiled by the host `compile()` | ~61× vs [`jsonata-python`](https://pypi.org/project/jsonata-python/) |
| Rust | **jsonata2rust** (this project) — [docs](https://docs.rs/jsonata2rust) · [crates.io](https://crates.io/crates/jsonata2rust) · [source](https://github.com/vlad-public-code/org.json-kula.jsonata2rust) | native closures; optional Cranelift machine code | ~8.5× vs [`jsonata-core`](https://crates.io/crates/jsonata-core) 2.3.4 (~12.5× with Cranelift) |

Each figure is that project's own measurement against its own runtime's reference implementation, on the same
expression and input document; they are not comparable to each other as absolute speeds. The Rust figure is a
geometric mean over 31 benchmark cases against the fastest existing Rust crate, a tougher baseline than the
tree-walking interpreters the other rows are measured against (`jsonata-core` already compiles to bytecode). On the
shared analytical fixture the evaluation time was 15 us here on 2026-12-21 (13 us with Cranelift), against 9.5 us for
the Java port (same day; 14 us on 2026-12-19 with the same jar) and 17 us for jsonata2js (2026-11 run); see [docs/benchmarks.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/benchmarks.md).

The JVM implementation is the original, and is the compiler behind [valem.run](https://valem.run/)'s reactive
computation engine.

## Not in scope

Build-time translation to Rust source, WASM and async evaluation (SPEC non-goals); a JIT is available only as the
opt-in Cranelift kernels described above. Native functions are synchronous. The compiler's modules (`parser`, `ir`,
`compile`, ...) are crate-private; the supported API is what the crate root re-exports plus the `api`, `error` and
`runtime` value types (items hidden from the documentation, such as `__private`, carry no stability promise).

## Contributing and support

Issues and pull requests are welcome. Before sending a change run the quick test set from
[docs/test-results.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/docs/test-results.md) (it needs `--features conformance-tests`); a change must keep the official suite at
1,686 / 1,686 for both input kinds and, with the `cranelift` feature, in JIT mode (`J2R_CRANELIFT=1`). Report a panic
or a result that differs from the reference JSONata as a bug and include the expression and input. Report security
issues privately, as described in [SECURITY.md](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/SECURITY.md).

## License

MIT, see [LICENSE](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/LICENSE). Portions are derived from [jsonata-js](https://github.com/jsonata-js/jsonata)
(MIT, © IBM Corp.): the vendored official test suite under `tests/test-suite` (which carries its own `LICENSE`) and
the translated parser, error catalogue, signature, date/time and number-formatting code; the upstream notice is
reproduced in [LICENSE](https://github.com/vlad-public-code/org.json-kula.jsonata2rust/blob/main/LICENSE).
