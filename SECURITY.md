# Security Policy

## Supported versions

| Version | Supported |
|---------|-----------|
| 0.1.x   | yes (latest patch release only) |
| < 0.1   | no |

## Reporting a vulnerability

Please do **not** open a public issue. Report privately through GitHub's private vulnerability
reporting for the repository: <https://github.com/vlad-public-code/org.json-kula.jsonata2rust/security/advisories/new>
(the "Report a vulnerability" button on the repository's Security tab). Private vulnerability
reporting must be enabled in the repository settings for that link to work.

Include the crate version, the enabled features (`serde_json`, `cranelift`), the platform, the
JSONata expression and input (or a Rust snippet) that reproduce the problem, and the observed
behaviour. We aim to acknowledge reports within 3 working days and to publish a fix and a GitHub
Security Advisory / RustSec advisory within 30 days for confirmed issues. Credit is given unless
you ask otherwise.

## Threat model

jsonata2rust compiles JSONata expressions into Rust closures (optionally native code via Cranelift)
and evaluates them over JSON documents.

In scope (we treat these as vulnerabilities):

* Memory unsafety or undefined behaviour reachable through the **supported public API** (items
  re-exported at the crate root, the `api` and `error` modules and the `runtime` value types)
  with any expression and any input.
* A panic, stack overflow or abort reachable from an expression or input when the expression was
  compiled with `Limits` (for example `CompileOptions::untrusted()`), on a thread with the stack
  described below and with `panic = "unwind"`.
* Resource use (memory, CPU) that exceeds the configured `Limits` by more than a small constant
  factor.
* Information leaking between evaluations, `Scratch`es, `Expression`s or `Engine`s.
* Any way for an expression to reach the file system, environment, network, processes or host
  memory.

Out of scope:

* Resource exhaustion when no `Limits` are configured (JSONata is Turing-complete). Without
  limits, string results of built-ins are still capped at 512 MiB (`D1015`) and the evaluation
  arena at 4 GiB on 64-bit targets (`D1014`), but CPU time is not bounded.
* Items hidden from the documentation (`#[doc(hidden)]`, such as `__private`), host-registered
  native functions, and incorrect bounds passed to the `unsafe fn set_thread_stack_bounds`.
* Builds with `panic = "abort"`: an allocation that crosses the arena limit inside one step is
  turned into `D1014` by catching the arena's allocation panic, which needs `panic = "unwind"`.
* The randomness quality of `$random` / `$shuffle` (not cryptographic) and the wall clock exposed by
  `$now` / `$millis`.
* Denial of service through the optional `cranelift` feature when it is enabled for untrusted
  expressions (not recommended; `CompileOptions::untrusted()` leaves it off, and limits turn it
  off).
* Timing side channels between tenants that share one `Engine` (its `$eval` cache and shape table
  are shared; use one `Engine` per tenant).

## Hardening recommendations

The README section "Untrusted expressions" explains these in context.

* Compile untrusted expressions with `CompileOptions::untrusted()` (or `Limits::untrusted()` plus
  your own values): 1 s of wall-clock time, nesting depth 1,000, 64 MiB of arena, ranges of at
  most 1,000,000 items, `$eval` text of at most 64 KiB, expression text of at most 64 KiB, no
  Cranelift. Compile once and cache the `Expression` by text.
* Cap the input size before `Engine::parse_json` / `Expression::evaluate_serde`: the arena limit
  does not count the `Document` or the caller's `serde_json` tree.
* Use one `Engine` per tenant or trust domain: shapes, interned keys, registered natives and the
  `$eval` cache are engine-wide. Replace an engine when `Engine::stats().shapes_full` is set.
* Bound the size of serialised results (`Expression::evaluate_to_writer` with
  `JsonOptions::with_max_bytes`, `Value::to_json_string_limited`, `Value::write_json_limited`):
  a result that shares sub-values can serialise to far more text than it occupies.
* Bound what a worker keeps after a large evaluation with `Scratch::with_retain_limit`, or release
  it with `Scratch::shrink_to` (a `Scratch` also releases outlier capacity on its own).
* Evaluate on threads with at least 2 MiB of stack. Where the platform cannot report stack bounds
  (anything but Windows, Linux, Android, macOS, FreeBSD, DragonFly and NetBSD), the guard assumes
  1 MiB below the point of the first evaluation on the thread, so at least 1 MiB + 160 KiB must be
  free there. Never call `set_thread_stack_bounds` with guessed values.
* Keep `panic = "unwind"` (the default), and run evaluations of untrusted expressions in a worker
  process with an OS memory and CPU limit when a process abort on a system allocation failure,
  or a host native function that does not return, must not take the service down.
* Do not feed input text to `$eval`. If you do not need `$eval`, shadow it: register a native
  named `eval` that returns an error.
* Treat `JsonataError::message` as tenant data (arguments in messages are cut to 1 KiB, values to
  256 bytes); log `code` and `position`.
