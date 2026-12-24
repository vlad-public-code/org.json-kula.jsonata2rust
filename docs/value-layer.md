# Value layer

Status: as built for 0.1.0 (2026-12-20). Code: `src/runtime/{value,arena,shape,document,json,number,ctx,stack,budget}.rs`,
`src/api.rs`. Public: the `runtime` modules `arena`, `ctx`, `document`, `json`, `number`, `shape`, `stack` and
`value` (with no stability promise beyond the types the crate root re-exports); `builtins`, `lambda`, `path`
and `budget` are crate-private.
Spec references: D1, D2, D3, D11, D12, D16, D17.

## 1. Mental model

| Thing | What it is | Lifetime / ownership |
|---|---|---|
| `Engine` (`Arc<EngineInner>`) | interner + shape table. `Send + Sync`, cheap to clone | outlives every `Document`/`Expression` built from it (they hold the `Arc`) |
| `Document` | ingested JSON: own `Bump` + root `Value`. Immutable, `Send + Sync` | `doc.root()` borrows the document |
| `Scratch` | per-thread `Arena` + `$eval` keep-alive list + retention policy. `Send`, not `Sync` | `scratch.reset()` needs `&mut`, so no result can still be alive |
| `Arena` | `bumpalo::Bump` wrapper; all constructors take `&self` | values it creates are `Value<'a>` with `'a` = borrow of the arena |
| `Value<'a>` | 16-byte `Copy` tagged union (thin pointers or inline scalars) | covariant in `'a` |
| `Ctx<'a>` | what a native function receives: `arena`, the clock (`now()`), `call(func, args)`, `object_from_pairs`; the engine and evaluator fields are crate-private | one per evaluation, created only by the evaluator (`!Send`) |

`Value<'a>` is **covariant**: a `Value<'doc>` and a `Value<'scratch>` unify at the shorter
lifetime, so a result can point into the input document *and* the scratch arena.

Variants: `Undefined, Null, Bool, Number(f64), String(&StrBox), Array(&ArrayData), Object(&ObjectData),
Function(&FuncData), Regex(&RegexData), ForeignObject(&serde_json::Map), ForeignArray(&Vec<serde_json::Value>)`
(the last two behind the default `serde_json` feature, D17).

The foreign variants are borrowed nodes of a caller-owned `serde_json` tree. Foreign *scalars* never
exist as a variant: they are converted when read (`Value::from_serde`, or implicitly by an accessor
that takes `&arena`). A foreign string becomes a `StrBox` header allocated in the arena that points at
the caller's bytes (nothing is copied; the ASCII flag is computed on first use).

## 2. Accessors (all work on native and foreign input)

Accessors that can yield a foreign string take the evaluation `&'a Arena`; everything else does not.

| Accessor | Returns | Notes |
|---|---|---|
| `is_undefined/null/bool/number/string/array/object/function/regex()` | `bool` | `is_array`/`is_object` are true for native and foreign |
| `as_bool() / as_f64() / as_str() / as_str_box()` | `Option<..>` | `as_str` is `Option<&'a str>` |
| `str_char_len()` | `Option<usize>` | code points; O(1) for ASCII (flag eager for native strings, lazy for foreign) |
| `type_name()` | `&'static str` | JSONata `$type` names |
| `array_len()` | `usize` | 0 for non-arrays |
| `array_get(i, &arena)` | `Value` | `Undefined` when out of range |
| `array_iter(&arena)` | `ArrayIter` (`ExactSize`) | empty for non-arrays |
| `array_slice()` | `Option<&[Value]>` | native arrays only, for fast paths |
| `array_flags()`, `is_sequence()`, `is_cons()`, `keeps_singleton()` | | foreign arrays have no flags |
| `object_len()` | `usize` | |
| `object_get(key, &arena)` | `Value` | `Undefined` when absent; by string |
| `object_get_sym(sym, name, &arena)` | `Value` | by interned symbol; `name` is used for dictionary/foreign objects |
| `object_get_cached(&FieldCache, sym, name, &arena)` | `Value` | inline-cache path for compiled field-access sites |
| `object_iter(&arena)` | `(&str, Value)` | insertion order (native); the caller's map order (foreign) |
| `boolean_cast()` / `truthy()` | `Option<bool>` / `bool` | JSONata `boolean()` (arrays: any truthy member; functions false) |
| `deep_equal(other)` / `jsonata_eq(other)` | `bool` | `isDeepEqual`; `jsonata_eq` is the `=` operator (false if either side is undefined). Works across input kinds |
| `collapse_sequence()` | `Value` | end of jsonata `evaluate`: empty sequence -> undefined, 1-item -> item unless keep-singleton |
| `write_json(&mut dyn Write)`, `write_json_opts`, `to_json_string[_opts]`, `to_serde()`, `impl Serialize` | | see section 5 |

Compiled field-access sites own a `FieldCache` and a `(Symbol, name)` pair interned at compile time via
`engine.intern(name)`. Cache hit = one integer compare + indexed load; miss = shape lookup then update.
Dictionary-mode objects (more than `MAX_SHAPE_KEYS` = 128 keys, a key longer than `MAX_SHAPE_KEY_BYTES` =
256 bytes, or once the engine's shape table is full: `MAX_SHAPES` = 65,536 shapes or `MAX_SHAPE_SLOTS` = 2^20 key
slots) bypass the cache and use a per-object hash index keyed with the engine's random seed. Ingest stops interning
new keys once the table is full (`MAX_INGEST_SYMBOLS` = 2^20, `MAX_INGEST_SYMBOL_BYTES` = 32 MiB); objects built
during evaluation add at most `MAX_RUNTIME_SHAPES` = 4,096 shapes. `Engine::stats()` reports the sizes.

### Constructors (on `Arena`, all `&self`)

| Constructor | Notes |
|---|---|
| `str(&str)`, `str_concat(&[&str])` | copy into the arena; ASCII flag eager |
| `str_ref(&'a str)` | header only, points at caller bytes, ASCII lazy |
| `str_from_arena(&'a str)` | header only for text you already placed in the arena (`alloc_str`) |
| `array(&[Value], flags)`, `array_from_slice`, `array_from_vec`, `array_from_iter` | `flags::{SEQUENCE, KEEP_SINGLETON, CONS}` |
| `vec()` / `vec_with_capacity(n)` | arena-backed growable buffer; finish with `array_from_vec` |
| `sequence(&[..])`, `sequence_from_iter(iter)`, `create_sequence(iter)` | jsonata `createSequence` |
| `with_flags(v, flags)`, `keep_singleton(v)` | new header over the same items |
| `flatten(v)` / `flatten_into(v, &mut vec)` | jsonata `flatten`: deep, plain array result |
| `ctx.object_from_pairs(&[(&str, Value)])` (on `Ctx`) | skips `Undefined` values, duplicate keys: first position, last value; shares shapes (within the run-time shape budget), falls back to a dictionary |
| `object_with_shape(shape, &[Value])`, `object_like(like, &[Value])` | an existing shape; lengths are checked |

Nothing in the arena is dropped. Only put `Copy`/plain-data headers there (everything above does).

## 3. Lifetime rules for the compiler and the built-ins

1. A function that creates values has signature `fn f<'a>(ctx: &mut Ctx<'a>, ..., Value<'a>) -> Result<Value<'a>>`.
   Allocate with `ctx.arena` (type `&'a Arena`) so results have the same `'a` as the inputs.
2. Never store a `Value` in anything that outlives the evaluation (`Expression`, `Engine`). Constants live in a
   constant arena owned by the `Expression`; evaluation borrows it.
3. Results borrow the `Expression`, the `Scratch` *and* the `Document`/`serde_json::Value`: a result may point
   into the expression's constant pool (string literals, regexes, the code of function values) as well as into
   the input and the evaluation arena. The borrow of the expression is shared, so it does not limit repeated or
   concurrent evaluation; it does mean the expression must be bound with `let` before a result is kept
   (`compile(..)?.evaluate(..)` in one statement is `E0716`). To keep a result past `reset()`, the input or the
   expression, call `to_serde()` / `to_json_string()` first, or evaluate with `evaluate_owned` /
   `evaluate_serde_owned` (an owned `serde_json::Value`, `None` for undefined), `evaluate_json` or
   `evaluate_to_writer`.
4. `Document` and `Expression` keep an `Arc<EngineInner>`; `&Shape` inside a value is valid while either is.
   Do not stash a `&Shape` in a type that can outlive its engine.
5. `Value` has no `Drop` and `Arena` never runs destructors. `RegexData` (which owns a compiled regex) must be
   owned by the `Expression`/`Engine` (or a `Box::leak`), and values only hold `&RegexData`.
6. Keep `Value<'a>` covariant: do not put `Cell<&'a ..>`, `fn(&mut Ctx<'a>)` or other invariant types
   inside `FuncData`/`Value`. Function pointers stored in values are higher-ranked (`for<'x> fn(&mut Ctx<'x>, ..)`);
   a closure record's opaque body is `&'a (dyn Any + Send + Sync)` (owned by the `Expression`).
7. `Ctx::call(func, args)` goes through the evaluator's call hook (`compile::call::hook`: signature checks, limits,
   trampoline).
8. Errors: `crate::error::Result<T>` (`Box<JsonataError>`); `runtime::err(code, msg)` builds one.

## 4. Writing a native function (`$map`-like)

The crate's own built-ins follow this pattern; a host function is registered with `Engine::register_function`
(see the README) or bound per evaluation with `Bindings::set_function`.

```rust
use jsonata2rust::runtime::{flags, Ctx, NativeFn, Value};
use jsonata2rust::error::Result;

fn map<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let (arr, f) = (args[0], args[1]);
    let items: Vec<Value<'a>> = arr.array_iter(ctx.arena).collect();   // native or foreign input
    let mut out = ctx.arena.vec_with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        let r = ctx.call(f, &[*item, Value::Number(i as f64), arr])?;  // calls a lambda/builtin/partial
        if !r.is_undefined() { out.push(r); }                          // undefined results are dropped
    }
    Ok(ctx.arena.array_from_vec(out, flags::SEQUENCE))                // caller applies collapse_sequence
}
// A host function is registered by pointer: `engine.register_function("mymap", "<af:a>", map)`.
// The crate's built-ins are `static` entries the compiler resolves directly (no allocation per use):
static MAP: NativeFn = NativeFn { name: "map", min_args: 2, max_args: 2, call: map };
```

Public `Ctx` members: `arena: &'a Arena`, `now()` (the evaluation's clock, read lazily once per evaluation, for
`$now()`/`$millis()`), `call(func, args)` and `object_from_pairs(pairs)`. A `Ctx` cannot be built outside an
evaluation. `args[0]` panics when the function is called with fewer arguments than its signature allows; use
`args.first()` or a signature with fixed arity.

## 5. Ingest and serialisation

* `Engine::parse_json(impl AsRef<[u8]>) -> Result<Document>`: hand-written parser straight into the arena
  (no intermediate tree). Errors have code `J0001`, with byte position and line/column in the message.
  Full escapes and surrogate pairs; a *lone* surrogate escape becomes U+FFFD (UTF-8 cannot represent it);
  numbers are `f64` (out-of-range like `1e400` parse to infinity as `JSON.parse` does; serialising them errors);
  duplicate keys: first position, last value; nesting limit `MAX_DEPTH` = 256 (`J0001` "nesting too deep").
  Steady-state ingest takes no lock: a per-thread cache maps `(parent shape, key)` to the child shape.
* Serialisation (`runtime/json.rs`): undefined omitted from objects and filtered from arrays; top-level
  undefined writes nothing; functions/regex write `""`; `-0` writes `0`; numbers use JS `Number#toString`;
  `JsonOptions { normalise_numbers: true, indent }` (also `JsonOptions::for_string(prettify)`) applies
  `Number(x.toPrecision(15))` to non-integers like `$string` does and pretty-prints with N spaces.
  Non-finite numbers are errors: `D3001` at top level, `D1001` nested (as `$string`/`isNumeric`).
  Strings are escaped like `JSON.stringify` (U+2028/2029 and DEL are written raw).
  `to_serde()` yields integers for integral numbers (`1`, not `1.0`); `Undefined` -> `Null`.
  `serde_json::Map` is key-sorted unless the caller's build enables `preserve_order`.
* Number helpers: `runtime::number::{js_number_to_string, normalise_15}`.

## 6. Unsafe inventory (D16)

Every `unsafe` block, `unsafe fn` and `unsafe impl` of the crate (unit tests aside). Each site has
a `// SAFETY:` comment; `#![deny(unsafe_op_in_unsafe_fn)]` and
`#![warn(clippy::undocumented_unsafe_blocks)]` are set at the crate root.

| Where | What | Why it is sound |
|---|---|---|
| `runtime/arena.rs` | `unsafe impl Send for Arena`; the **extendable tails** of `str_append_parts` / `append_values` : `copy_nonoverlapping` / `ptr::write` into the spare capacity behind the last string or array the arena built, `slice::from_raw_parts` and `str::from_utf8_unchecked` (`str_at`) over the extended buffer | the arena records the last tail it built (pointer, length, capacity, in `Cell`s; `Arena` is `!Sync`). An extension happens only when the left operand is exactly that tail (same pointer and length), and writes only `[len, total)`, which no live reference covers: every view of the buffer was created at its allocation or at an earlier extension and covers `[0, len)` at most; once the record moves to a new buffer it never returns. The write pointer comes from `alloc_layout`, so it has provenance over the whole buffer, and the slice is formed only after the writes. The record is updated only after all writes, and `reset` clears it. Only whole valid UTF-8 strings are joined. Full argument: `arena.rs` module docs, "Unsafe: the extendable tails"; audited by reading (the two problems found, a wrong NaN-scan key and a double reservation under an arena limit, are fixed and covered by `tests/security.rs`) |
| `runtime/shape.rs` | `unsafe impl Send/Sync for ShapePtr`; `&*p` producing `&'a Shape` in `shape_by_id`, `shape_child` (transition-cache hit) and `shape_child_slow` (existing and new transition); `Box::from_raw` in `ShapeTable::drop` | shapes are `Box::leak`ed, immutable, never moved or freed until the table drops, and every reference borrows the engine; transition-cache entries (keyed by engine id and a seeded key hash, every hit verified against the shape's key) are only dereferenced while their engine id matches the calling engine, and ids are never reused |
| `runtime/document.rs` | `transmute::<Value<'_>, Value<'static>>` of the root, stored in `MaybeUninit` (Miri's field retagging otherwise flags the self-reference when a `Document` is moved) and read with `assume_init` in `root()`; `unsafe impl Sync for Document`; in `shrink_to_fit` the same transmute for the copied root and a `&*` of the source object's shape | the root points only into the document's own `Bump` (heap chunks, stable when the struct moves) and into engine shapes kept alive by the `Arc`; the parser's two lifetimes prove no input text reaches a value; `root()` re-shortens the lifetime; after `parse` nothing touches the `Bump` (its size is stored), so shared access only reads immutable values. `shrink_to_fit` takes `&mut self` (no borrowed value can be alive), copies into a fresh `Bump`, replaces the root before the old bump is dropped, and leaves `self` untouched if the copy panics |
| `runtime/ctx.rs` | FFI in `current_stack_bounds`: `GetCurrentThreadStackLimits` (Windows 8+, not on `*-win7-*`), `pthread_getattr_np` / `pthread_attr_getstack` / `pthread_attr_destroy` (Linux, Android), `pthread_get_stackaddr_np` / `pthread_get_stacksize_np` (macOS), `pthread_attr_init` / `pthread_attr_get_np` / `pthread_attr_getstack` / `pthread_attr_destroy` (FreeBSD, DragonFly, NetBSD; not compiled or run so far) | plain queries of the calling thread into local out-parameters; the 64-byte attribute buffer is at least as large as `pthread_attr_t` on glibc, musl, bionic and the BSDs, and is destroyed after use |
| `runtime/stack.rs` | `pub unsafe fn set_thread_stack_bounds` | not unsafe inside; it is `unsafe` because the bounds it pins turn off detection and every native-stack guard trusts them (contract in its `# Safety` section) |
| `compile/mod.rs` | `unsafe fn extend` (widen a borrow to the evaluation lifetime); `unsafe impl Sync for Pool`; `transmute` to `Value<'static>` in `Pool::str` / `Pool::func`; `&*p` of a boxed regex in `Pool::regex` | the pointees (closure tree, pool arena, boxed regexes) are owned by the `Expression`, which every evaluation borrows, or by an `$eval` entry kept alive by the `Scratch`; the pool arena is only allocated from while compiling (before the `Expression` is shared) |
| `compile/call.rs` | `unsafe impl Send/Sync for Closure`; `Closure::code` / `Closure::env` derefs; the reusable `spare` frame deref in `run_closure`; the `LambdaCode` deref of a pending tail call in the trampoline; `extend` of an `$eval` scope; `&*(data as *const CmpSpec)` in `cmp_eval` | a `Closure` lives in one evaluation's arena and is only reached from that evaluation's values; calling it needs the evaluation's `&mut Ctx`, which is `!Send + !Sync` (explicit marker), so its `Cell`s are never touched by two threads. One exception, stated in the SAFETY comment: the static `PENDING_CL` marker is shared by all threads and is sound because its `spare`/`busy` cells are never written (it is not a `User` closure). The pending record holds `(code, function, arguments)` by value; it is written by a thunk node and taken by the trampoline of the same evaluation before anything else runs, and cleared when a guard error discards it. Code and comparator specs point into the running expression's closure tree |
| `compile/eval.rs` | `unsafe impl Send/Sync for EvalBinding`; frame and scope derefs in `bound_eval`; `extend` of a cached entry's code | same argument as `Closure`; the cache entry's `Arc` is held in the `Scratch`'s keep-alive list until the next reset, so cache eviction cannot free running code |
| `compile/fastpath.rs` | `unsafe impl Send/Sync for ObjFast`; `&*of.shape` | the shape belongs to the engine of the running `Expression` (held by its `Arc` for the whole evaluation) and is only read |
| `compile/fuse.rs` | calls of `HofKernel::run` (an `unsafe fn`) and `Vec::set_len` after a `$map`/`$filter` kernel | the output buffer has capacity for the whole input array and does not alias it; the kernel deopts on anything but a native array and returns how many values it wrote; `Value` is `Copy`, so an abandoned partial write leaks nothing |
| `jit/*` (feature `cranelift`) | `transmute` of finalized code addresses to `KernelFn` / `FilterFn` / `HofFn` and calls of them (since 2026-12-21 the address is late-bound: read with acquire ordering from the kernel's `Entry`, which `Jit::finish` sets with release ordering after the single `finalize_definitions` of the expression; an unset entry means deopt, nothing is called); `extern "C"` helpers (`field_slow`, `str_eq`) dereferencing pointers handed over by generated code; the layout probe's raw reads (`layout.rs`); `unsafe impl Send/Sync for Jit`; `free_memory` in `Jit::drop`; `unsafe fn HofKernel::run` | see the `jit` module docs: the code is generated with exactly these signatures, reads only structures whose layout the probe verified at start-up (otherwise the JIT stays off; x86_64 and aarch64 little-endian only), deopts on every tag it does not handle, never allocates, writes only caller-provided buffers and its inline caches, and its memory is freed only when the owning `Expression` is dropped; code generation runs under `catch_unwind` and a panic disables the JIT for that expression |

Not `unsafe`, but part of the same contract: `Expression::run` sets the arena's allocation limit and evaluates
inside `catch_unwind(AssertUnwindSafe(..))`, mapping bumpalo's allocation panics to `D1014` and re-raising every
other panic. It is sound because bumpalo fails before mutating the arena, the evaluation's result is discarded,
state outside the `Ctx` uses poison-tolerant locks or `RefCell`s released on unwind, and nothing in the arena has
a destructor. It needs `panic = "unwind"`.

`value.rs`, `json.rs`, `number.rs`, `budget.rs`, `path`, `lambda`, the built-ins, the lexer, parser, analyzer,
optimizer and IR lowering contain no `unsafe` outside unit tests (`value.rs` has one in a test). Process-global and
thread-global items: `ENGINE_IDS` (an `AtomicU64` counter), the list of live engines and its drop epoch, the
signature table of registered functions (all synchronised), and per-thread caches (shape transitions, stack
bounds, the stack-trip flag, the walk-time budget, `$toMillis` picture plans). `$random` state is per evaluation.

Miri: the thread tests and the runtime unit tests ran under Miri on 2026-11-14, before the extendable tails, the
pending tail calls, the caught allocation panic and `shrink_to_fit` existed. Those were audited by reading.
The CI Miri job (`runtime::tests`, `runtime::arena`, `runtime::shape`, `runtime::value` and the thread
tests) covers them once CI runs. The JIT cannot run under Miri.

## 7. Evaluator additions (history, milestones 4-5)

* `api::Expression` is real (see `docs/design.md`): `Engine::compile / compile_with`, `evaluate`,
  `evaluate_serde`, `evaluate_with`, `evaluate_with_opt`, `evaluate_serde_with_opt`, `bindings()`,
  `evaluate_json`, `explain`, `Engine::register_function(name, signature, fn)`.
* `Scratch` owns a keep-alive list for `$eval` code; `reset()` clears it. Every `evaluate*` resets.
* `flags::TUPLE` (tuple stream) and `flags::OUTER` (root array wrapped in a singleton sequence)
  were added.
* `Ctx` gained evaluator fields (`depth`, `call_depth`, `limits`, `eval_*`, `keepalive`, the pending
  tail call, the `$random` stream); all of them and every constructor are crate-private. The call hook
  installed by `Expression::evaluate*` is `compile::call::hook` (signature validation, trampoline).
* `NativeFn` has no `signature` field: a built-in's signature is applied only when the function
  pointer *is* that built-in (never by name); registered functions keep theirs in a side table keyed
  by function pointer (`Engine::register_function`).
  Builtins are called with arguments already validated/coerced: omitted optional parameters arrive
  as `Undefined`, a `-` parameter is filled with the call-site context item.
* `runtime::lambda::function_arity(f)` (crate-private) gives the arity of a function value.
* `LambdaData::code` of compiled lambdas is a `compile::call::Closure`; foreign lambdas created
  by builtins (`code: &()`) are called through their own `call` pointer.
