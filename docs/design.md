# Evaluator design

The evaluator as built (0.1.0, 2026-12-20). Code: `src/analysis`, `src/ir`, `src/compile`, `src/runtime/{lambda,path}`,
`src/jit` (feature `cranelift`), `src/api.rs`. All of these modules except `api` are crate-private.
Reference semantics: jsonata 2.2.x `jsonata.js` (`evaluate*`), `signature.js`.

## 1. Pipeline as built

```
text --parser::parse--> Ast --optimizer::optimize--> Ast        (optimizer skipped when limits are on)
  --ir::lower::lower_program--> ir::Program   (names -> (hops, slot), frames, tuple-mode decisions)
  --compile::Compiler::node--> Code           (boxed closures; constants in a Pool)
Expression { root: Code, pool, global_names, limits }   (the AST and the IR are dropped; `explain` re-lowers the source)
evaluate: Scratch::reset -> Ctx -> global Frame -> root(ctx, input, frame) -> Value
```

`Code = Box<dyn for<'a> Fn(&mut Ctx<'a>, Value<'a>, &'a Frame<'a>) -> Result<Value<'a>> + Send + Sync>`.
`Expression` is `Send + Sync` and reusable; every `evaluate*` resets the `Scratch` first (it takes
`&mut Scratch`, so the previous result is dead).

The `'a` of a result covers the `Expression` (`&'a self`) as well as the input and the `Scratch`:
string constants, regexes and the code of function values live in the expression's `Pool`, and a
result points at them instead of copying them into the arena. The expression borrow is shared, so
it costs nothing for repeated or concurrent evaluation; a caller who needs a result that borrows
nothing uses `evaluate_owned` / `evaluate_serde_owned` (an owned `serde_json::Value`, through
`Value::to_serde`), `evaluate_json` or `evaluate_to_writer`.

## 2. IR (`src/ir`)

`ir::Node { pos, kind, keep_array, preds, preds_tuple, group }` mirrors jsonata's `evaluate` wrapper:
predicates, group-by and the sequence collapse are applied around every node. Kinds: `Const`,
`Regex`, `Context`, `Var(Loc)`, `VarUnbound`, `Builtin`, `Name`, `Wildcard`, `Descendant`, `Path`,
`Binary`, `Negate`, `Bind`, `Apply`, `Array`, `Object`, `Cond`, `Call`, `Partial`, `Lambda`,
`Thunk`, `Block`, `Transform`. `Expression::explain()` prints the plan (frame layout, which
paths run in tuple mode, resolved built-ins).

## 3. How names resolve (`src/analysis`, `src/ir/lower.rs`)

Run-time environment = a chain of arena-allocated `Frame`s (parent link + `Cell` slots). Every
frame corresponds to exactly one compile-time `Scope`:

| scope | when a frame exists | slots |
|---|---|---|
| Global | once per evaluation | `$$` (slot 0), external bindings, shadowable built-ins, top-level `:=` |
| Lambda | per call | params, then `:=` made directly in the body |
| Block | per evaluation of a `( ... )` that directly contains `:=` (else no frame) | those bindings |
| Tuple | per tuple of a tuple-mode step, filter item, sort item, group item | named (dynamic) |

A reference is resolved by walking the scope stack innermost-first:

* found in a Lambda/Block/Global scope -> `Slot { hops, slot }`;
* found in a Tuple scope's `tuple_vars` (`@$x`, `#$i`, `%` labels of the path *and of nested
  paths*) -> `Dyn(name)`, a by-name walk over named frames;
* a `:=` slot starts as an *unbound marker* (NaN with a private payload); the read falls back to
  the same name in the next outer scope (`VarUnbound`), reproducing jsonata's "lookup falls
  through until the binding executes" (needed by `$step := ($step ? $step : 1)`);
* free name that is a built-in/registered function -> `Builtin` (a direct `&'static NativeFn`;
  the global-frame slot of that name overrides it when a binding is supplied);
* other free names -> external-binding slots in the global frame (`Bindings` fill them by name);
* inside `$eval`: the scope chain of the call site is snapshotted (`EvalScope`) so the evaluated
  text is lowered against the same frame layout; unknown names become `Dyn`.

Lambdas are `FuncData::Lambda` whose `code` is a `Closure { code ptr, defining frame ptr }`
(arena allocated; `captured[0]` is the context item at creation, as in jsonata). Calls go through
`compile::call::apply`: signature validation (port of `signature.js`, regex over type symbols),
dispatch, error attribution (`position`, `token`), and the tail-call trampoline: the parser
wraps tail calls in `thunk` lambdas, `apply` loops on them, so 1e6-deep tail recursion uses
constant native stack. Non-tail recursion is capped by `MAX_CALL_DEPTH` (2800, `D1011`) and by a
remaining-stack check (see section 6).

**Tail calls (pending slot).** The lowering marks calls in tail position of a lambda body (the body,
the branches of a conditional, the last expression of a block; never `$eval`, never with a
predicate) as `Kind::Thunk`. A thunk node evaluates its callee and arguments where it stands, like
any call, then stores `(code, function, arguments)` in `Ctx::pending_tail` (up to 8 arguments
inline, more in `Ctx::pending_spill`) and returns the static marker `PENDING_TAIL`. Every path
that runs a lambda body (`hook`, `apply`, `finish_trampoline`) checks for the marker and calls the
recorded function in a loop. Nothing is allocated per iteration: a tail-recursive loop runs in
constant native stack and constant arena memory, and its lambda can reuse its frame. A guard error
after a thunk node clears the pending record (`guard_after`). Statically known built-ins in tail
position whose arguments already satisfy the signature are called directly, without the slot.

Signatures of built-ins live in `runtime::lambda::signature::BUILTIN_SIGNATURES` (the `NativeFn`
struct has no signature field; tell the compiler by name). Functions registered with
`Engine::register_function` carry their own, stored in a side table keyed by function pointer.

## 4. Tuple-mode decision rule (D6)

A path runs in tuple mode from its first step with the parser's `tuple` annotation (set by `@$x`,
`#$i`, and by `%` resolution) to its end; steps before that and all other paths use plain value
mode. Tuples are native objects with key `@` plus the bound names; a tuple stream is an array
flagged `flags::TUPLE`. Expressions inside tuple-mode steps (step, stages, sort terms, group-by)
are lowered inside a Tuple scope, so each tuple gets a named frame. Node-level predicates on a
node flagged `tuple` (`(a.b)[%.c = 1]`) get a Tuple scope as well.

## 5. Fast paths and fusion (D7/D8/D9)

Each item falls back to the generic code on anything it does not handle, and every one is checked
against `Engine::compile_reference` (no specialisations) by `tests/differential.rs`. Measurements:
`perf-log.md`.

* arithmetic/comparison: inline `f64` fast path (finite numbers), generic checked path otherwise;
* operand fusion (`ops::Operand`): constants, plain variable slots, the context item, `field` reads
  of the context item and `$var.field` are evaluated inline inside the binary closure or call (no
  indirect call); a field read falls back to the generic path code when the input is not an object
  or the field holds an array;
* `&` chains are flattened into one n-ary concatenation (`ops::concat_n`);
* field reads use the shape inline cache (`FieldCache`, `object_get_cached`);
* fast value-mode paths (`compile/fastpath.rs`): runs of plain field steps, step filters and direct
  indexes in one closure; object constructors with constant keys get their shape at compile time
  (`ObjFast`); a lone `name` on one item is read directly (no path loop);
* **single-pass path kernel** (`fastpath::run_kernel`, perf-log ninth entry): a path of 2 to 8 plain
  field names, each with at most one stage (`a.b.c`, `a.b[x > 1].c`, `a[0].b`, `a.b.c[-1]`), at most
  one of the stages able to fail or call code (anything but a literal index), is walked depth
  first: every item goes through the remaining steps at once and the final values are appended to
  one output vector, so no step builds a sequence. Exactness rests on three points. (1) A path step
  is an order-preserving flat-map, so depth first visits the final values in the generic order;
  per item the kernel computes the value the step-wise code computes (`finish(lookup(..))`, then
  the stage as `run_filter` does: a literal index picks one item, a statically boolean predicate is
  streamed, any other predicate runs `run_filter` itself) and splices it one level, as
  `flatten_step`. (2) The last step's rule "exactly one result that is a non-sequence array is
  returned as it is" is global: the kernel counts the last step's results (an empty sequence a
  stage built counts too) and holds the first one back unspliced until a second arrives. (3) With at
  most one fallible step, that step sees its items in the generic order, so the first error is the
  same; a boolean predicate that answers a non-boolean (a built-in shadowed at run time) takes back
  what the item emitted (the later steps are pure lookups) and redoes it with `run_filter`. Tuple
  steps (`@`, `#`, `%`), `[]`, sort and group steps, a `$var` first step, code steps and limit-configured
  compiles never use it (under limits the steps are guarded code, so every node keeps its check).
  Foreign (`serde_json`) values go through the same per-item accessors (`lookup`, `array_iter`) as
  the step-wise code. The recursion is one native frame per step, at most 8;
* `$contains(x, "text")` and `$contains(x, /re/)` calling the built-in itself answer a string subject
  inline (`call::contains_code`); every other case, including a run-time shadowing binding, runs
  the full call;
* field operands read the shape slot inline (`Value::object_get_cached` inlines the cache hit and
  keeps the miss out of line); operator closures whose operands are no field reads use a lean
  operand reader so their code stays small (`Operand::get_lean`);
* fused aggregates (`compile/fuse.rs`): `$sum/$max/$min/$average/$count/$exists` over chains of
  plain names, `name[pred]` filters and `$var.field`, in one loop; `$map/$filter/$reduce` with a
  lambda literal iterate in place (`FusedHof`);
* **group-by fusion** (`fuse::GroupFast`): `x{key: $agg(f)}` and `x{key: {"k": $agg(f), ...}}` in
  one pass with per-group accumulators in the arena; any non-object item, non-string key or
  non-number value falls back to `pathc::run_group`. Group-by over tuple streams reduces per key
  (`pathc::reduce_tuple_stream`), so it is linear in the number of tuples;
* order-by: plain-name keys read through the inline cache (`pathc::NameKey`), numeric keys sorted
  as order-preserving `u64` keys, precomputed keys with a stable sort when every key is a finite
  number or string (otherwise the reference merge sort, so errors keep their order); comparator
  lambdas `function($l,$r){ $l.f OP $r.g }` compiled to a direct check (`CmpSpec`);
* lambda frame reuse when the body provably cannot capture its frame (`ir::may_capture_frame`,
  `Closure::spare`);
* signature validation uses a hand-written matcher; a call site whose arguments satisfy the
  signature as they are (`accepts_as_is`) or padded with undefined (`accepts_padded`) skips it.

Fusion applies only when the callee is the built-in itself (`compile::eval::is_builtin`, pointer
identity); a registered native or a binding with the same name gets the generic call. A general
stream mode (D5) and scan fusion across statements were measured as not worth their complexity
(`perf-log.md`, third pass).

**Arena behaviour that the compiler relies on.** Accumulators extend in place: `Arena` remembers the
last string and the last array built by `str_append` / `append_values` (pointer, length, capacity).
When the next `&`, `$append` or `[$acc, x, ...]` has exactly that value as its left operand, the new
items are written into the spare capacity behind it; otherwise a new buffer with doubled capacity
(or exact size when the arena limit would refuse the doubled one) is started. Existing views cover
only `[0, len)` and are never written, so older values stay valid. This makes `$reduce` and
recursive accumulation linear in memory. Objects built during evaluation with keys computed from
data may add at most `MAX_RUNTIME_SHAPES` (4,096) shapes to the engine; past that budget they use
existing shapes or dictionary mode.

## 6. Limits (D14)

`CompileOptions::default().with_limits(Limits::new().with_max_depth(..).with_timeout_ms(..)
.with_max_arena_bytes(..).with_max_sequence(..))` (or the `untrusted()` presets) through
`Engine::compile_with`. When `max_depth`, `timeout_ms` or `max_arena_bytes` is set
(`Limits::any()`), the optimizer, the operand fusion, the fused aggregates and group-by, the direct
comparator check and the Cranelift kernels are skipped (specialisations that still evaluate every
nested plan node through its guard, such as the key-sorted order-by, constant-key objects,
single-index picks and lambda frame reuse, stay on), and every plan node is wrapped in a guard that
mirrors jsonata's `evaluate` entry/exit (depth + 1, check depth, arena bytes used and time; the
reference runner's `timeboxExpression` counts exactly these). Without them no guard code exists.
`u1001: true` (hidden, for the conformance runner) reports `U1001`, else `D1011`/`D1012`.

What the guards do not see is covered elsewhere:

* `max_sequence` (`D2015`) is checked by the range operator and `$append` before they allocate; a
  range above 1e7 is always `D2014`.
* `max_arena_bytes` is also checked at every lambda call and before large single allocations
  (`Ctx::check_alloc`: ranges, `$pad`, `$join`, `$split`, `&`), and `Expression::run` sets the arena's
  own allocation limit to the used bytes plus the limit (or `hard_arena_bytes`, 4 GiB by default),
  so a single built-in cannot allocate past it; bumpalo's allocation panic is caught and reported
  as `D1014`. System-heap temporaries (group-by index, `$distinct` set, sort keys) are counted too.
* `timeout_ms` is polled inside long built-in loops (`Ctx::check_time`: `$match`, `$split`,
  `$replace`, `$distinct`) and by the value walkers (`runtime::budget`: deep equality, flattening,
  serialisation, ...), which have no `Ctx`.
* Independently of limits: the native stack is checked against the thread's real bounds
  (`stack::low`, `Ctx::stack_low_now`, 160 KiB reserve) at calls, paths, groups, blocks,
  conditionals, constructors and in every data-recursive walker (`stack::trip`), giving `D1011`;
  `$eval` text is capped (`max_eval_source_bytes`, `D3120`) and `$eval` nesting at 256 (`D1011`);
  string results of built-ins are capped at 512 MiB (`D1015`); picture strings at 4 KiB (`D1017`).
* The expression text can be capped at compile time (`CompileOptions::max_source_bytes`, `S0219`);
  at most 64 Cranelift kernels are built per expression.

## 7. Built-in adaptations (in `compile::eval::builtin_table`)

* `$eval` is implemented here (needs the compiler); it replaces nothing in the builtin files.
  Its text is parsed, lowered against a snapshot of the call site's scopes (`EvalScope`) and
  compiled; the result is cached on the engine (`EvalCache`: at most 256 entries and about 4 MiB,
  texts up to 4 KiB, least recently used evicted first, keyed by text, limits and the generation of
  registered natives) and kept alive for the rest of the evaluation by the `Scratch`'s keep-alive
  list, whose cost is charged to the arena budget. A free built-in name inside `$eval` text is
  resolved by name at run time, so a caller binding of that name is seen. `$eval` used as a value
  is bound to the scope where it is referenced (section 8). Nested `$eval` errors are passed
  through unchanged (no re-quoting per level).
* `$string` is exposed with `max_args = 1`: JavaScript's arity of `string(arg, prettify = false)`
  is 1, which decides how many arguments `$map` & co pass to a function value (`$map(a, $string)`).
* The URL functions are wrapped so that malformed input raises `D3140` with the *quoted* value
  (`{{value}}` template) and so that the lone-surrogate marker produced by the lexer
  (U+FDD0, Rust strings cannot hold a lone surrogate) makes `$encodeUrl*` raise `D3140` like
  the reference's `URIError`. When `codec.rs` does this itself the wrappers can be deleted.

## 8. Deviations from jsonata.js

* `$eval` sees the lexical scope of its call site. jsonata's trampoline applies a *tail-called*
  `$eval` in the environment of the outermost call site instead, so there
  `function($e){ $eval("$e") }` cannot see `$e`; here it can. `$eval` used as a value
  (`$map(xs, $eval)`, `$e := $eval`, `~> $eval`, `$eval(?, ...)`) is bound to the scope, frame and
  context item where it is referenced.
* Lone surrogates in string literals become the noncharacter U+FDD0 (Rust strings cannot hold
  them), so two different lone surrogates compare equal and a genuine U+FDD0 passed to
  `$encodeUrl*` raises `D3140`.
* Characters outside the Basic Multilingual Plane (emoji) stay whole where jsonata-js works on
  UTF-16 code units: `$split("a😀b", "")` gives `["a","😀","b"]` (js: the two surrogate halves
  as separate strings), and regex `.` matches the whole character (js: one match per half).
  Rust strings cannot hold a lone surrogate, so the halves cannot be produced; `$length` and
  `$substring` count code points in both (`tests/regressions.rs`,
  `astral_characters_stay_whole`).
* Errors carry the call-site position when the callee did not set one; jsonata additionally
  overwrites positions on the way out. Positions are not part of the conformance check, so they
  can differ from jsonata-js; codes and message texts are checked. Many errors raised inside
  built-ins and by limits carry position 0.
* Regular expressions with the `i` flag use the Rust engines' Unicode simple case folding, so
  U+017F (long s) and U+212A (Kelvin sign) also match `[a-z]`/`\w`; JavaScript without the `u` flag
  does not fold them.
* Group-by key order for integer-like keys follows insertion order (JS objects order them first).
* `$transform` mutates a clone in JS; here edits are collected by object identity and the clone is
  rebuilt (`call::run_transform`), which matches except when an update reads fields of a
  descendant edited earlier in the same transform.
* Sort on a tuple stream keeps the tuple flag (JS drops it, which is observable only through a
  jsonata bug).
* A name bound by `:=` that is read before the binding executes falls back to the outer binding
  of the same name; names never bound in the global scope fall back only to built-ins.

## 9. Unsafe inventory

The complete inventory, value layer, compiler and JIT together, with the invariant of each site, is
in `docs/value-layer.md` section 6. On the evaluator side: `compile::Pool` and `compile::extend`
(constants and closure-tree data owned by the `Expression`, widened to the evaluation lifetime),
`compile::call::Closure` (arena records with raw code and frame pointers, the reusable `spare` frame,
the pending tail-call record), `compile::eval::EvalBinding` (`$eval` bound as a value),
`compile::fastpath::ObjFast` (a shape pointer) and the calls into JIT kernels in `compile::fuse`.

## 10. Cranelift kernels (`src/jit`, feature `cranelift`)

*Kernels*, not a second compiler. With `CompileOptions::with_cranelift(true)` and no depth, time or
arena limit, `compile_program` asks the JIT for machine code at three kinds of sites the closure
compiler has already fused:

* chain aggregates (`jit/chain.rs`): `$sum/$count/$max/$min/$average` over `a.b.c`, optionally with a
  `chain.(expr)` leaf (`$sum(a.b.(c * d))`);
* counting filters (`jit/expr.rs`): `$count(x[pred])` / `$exists(...)` where the predicate is in
  the kernel subset (fields, constants, variables, `+ - * / %`, comparisons, `and`/`or`, unary
  minus, string equality with a constant) and reads the element;
* lambda bodies of `$map` / `$filter` / `$reduce` (`jit/hof.rs`) in the same subset.

**Deopt contract.** A kernel only reads. On anything it does not handle (a foreign `serde_json`
node, an array-valued field, any tag above `TAG_OBJECT`, a non-finite number, a type error, a
dictionary-mode object on a cold cache) it returns *deopt*, and the closure code for the same site
runs from the start, so results and error codes are always the closure path's. Kernels never
allocate; `$map`/`$filter` kernels write into a caller-provided arena buffer and report how many
values they wrote. A kernel is used only when the callee is the built-in itself (`is_builtin`), and
the `$map/$filter/$reduce` hook runs only after the call's signature check has passed.

**Layout probe.** Generated code reads `Value` (`repr(u8)`, explicit tags), `ArrayData`,
`ObjectData` and `StrBox` (`repr(C)`) and the shape id directly. `jit::layout::probe` checks those
offsets against live instances once per process, and only on x86_64 and aarch64 little-endian
hosts; if it fails the JIT stays off. The host ISA is detected once per process; the `JITModule` is
created on the first kernel.

**Failure handling.** Code generation runs under `catch_unwind`; a panic, or a
`finalize_definitions` failure (no executable memory under a W^X policy or a missing JIT
entitlement), disables the JIT for that expression with the reason, and `explain()` shows
`cranelift: <sites> (then disabled: <reason>)`, `no eligible sites`, `not used (limits configured)`
or `not used (unsupported host or layout probe failed)`. At most 64 kernels are built per
expression. The Cranelift `Context` and `FunctionBuilderContext` are dropped at the end of
compilation (about 9 KB of heap stays per JIT expression).

**One code image per expression** (since 2026-12-21). Kernels are only
*defined* while the expression compiles (`Jit::define`); `Jit::finish`, at the end of
`compile_program`, calls `finalize_definitions` once for all of them (one relocation pass, one switch
of the code pages from writable to read+execute, one instruction-cache flush) and then publishes
each kernel's address into its late-bound `Entry` (an `Arc<AtomicPtr>`, release store; the kernel's
`run` loads it with acquire ordering, one load and a null test per kernel call, not per element).
Small kernels (0.6 to 1 KB of code each) now share pages: on Windows x86_64 the family fixture's
38 kernels take 6 executable pages instead of 38, an expression with 5 kernels 1 page instead of 5
(`cranelift-jit` still starts a new mapping when the next kernel does not fit the rest of the
current page). Compile time did not change measurably (finalizing was not the expensive part of
code generation on this host; within 3%). A kernel
whose entry is unset reports deopt without calling anything: that happens when finalizing fails
(no executable memory; the JIT is then disabled with the reason) or after a panic in code
generation (the module is then never finalized, since it may hold a half-registered function), so
both cases run the closure path, as before. W^X is unchanged (code is never writable and
executable at once), and the memory is still freed by `Jit::drop` with the `Expression`.

Tests: `tests/jit.rs` compares JIT, closures and the reference compiler over about 1,800 expression
/ input pairs incl. deopt cases, dictionary-mode objects, shape changes and concurrent use; the
official suite runs in JIT mode with `J2R_CRANELIFT=1`. They have run on Windows x86_64, on Linux x86_64
(GitHub-hosted, and glibc and musl in local containers), on aarch64 under QEMU and on macOS arm64
(GitHub-hosted) (`test-results.md`).
