//! Evaluation context handed to native builtins (and, later, compiled code).

use std::any::Any;
use std::cell::RefCell;
use std::sync::Arc;
use std::time::Instant;

use crate::error::Result;
use crate::runtime::arena::Arena;
use crate::runtime::lambda::Frame;
use crate::runtime::shape::EngineInner;
use crate::runtime::value::{FuncData, Value};

/// Hook used to call a `Value::Function`. The evaluator replaces the default
/// ([`default_call`]) with its own hook to add signature validation, depth/time limits and tail-call trampolining.
pub(crate) type CallHook<'a> = fn(&mut Ctx<'a>, Value<'a>, &[Value<'a>]) -> Result<Value<'a>>;

/// A comparator lambda compiled to a direct check (see `compile::call`): `eval(data, a, b)` answers
/// "is the lambda's result true for `(a, b)`" for plain numbers / strings, or `None` when the real
/// call must decide (other types, missing fields, errors).
#[derive(Clone, Copy)]
pub(crate) struct FastCmp {
    pub(crate) eval: for<'x> fn(*const (), &'x Arena, Value<'x>, Value<'x>) -> Option<bool>,
    pub(crate) data: *const (),
}

/// Looks up the [`FastCmp`] of a function value, if it has one.
pub(crate) type CmpHook<'a> = fn(Value<'a>) -> Option<FastCmp>;

fn no_cmp<'a>(_: Value<'a>) -> Option<FastCmp> {
    None
}

/// Optional evaluation limits (SPEC D14). All zero = unlimited (checks are not compiled in).
///
/// `#[non_exhaustive]`: build it with [`Limits::new`] (or `default()`) and the `with_*` methods.
///
/// ```
/// let limits = jsonata2rust::Limits::new().with_max_depth(200).with_timeout_ms(500);
/// assert_eq!(limits.max_depth, 200);
/// ```
///
/// **Untrusted expressions or input:** the defaults are "no limits" (JSONata is
/// Turing-complete), so an expression from a user can loop or allocate forever. Compile such
/// expressions with [`Limits::untrusted`] (or [`CompileOptions::untrusted`](crate::CompileOptions::untrusted),
/// which also caps the expression size) and see `SECURITY.md`:
///
/// ```
/// use jsonata2rust::{CompileOptions, Engine, Scratch};
/// let engine = Engine::new();
/// let opts = CompileOptions::untrusted();
/// let expr = engine.compile_with("($f := function($n){ $f($n + 1) }; $f(0))", opts).unwrap();
/// let doc = engine.parse_json("{}").unwrap();
/// let err = expr.evaluate(&doc, &mut Scratch::new()).unwrap_err();
/// assert!(err.code == "D1012" || err.code == "D1014", "{err}");
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Limits {
    /// Maximum nesting of `evaluate` calls (jsonata `stack`); 0 = unlimited.
    pub max_depth: u32,
    /// Wall-clock budget in milliseconds (jsonata `timeout`); 0 = unlimited.
    pub timeout_ms: u64,
    /// Maximum length of a range (`a..b`, jsonata `sequence`); 0 = unlimited.
    pub max_sequence: usize,
    /// Maximum bytes this evaluation may allocate in its arena; 0 = unlimited (but see
    /// [`hard_arena_bytes`](Self::hard_arena_bytes)). Counts only what the evaluation itself
    /// uses, not capacity a reused [`Scratch`](crate::Scratch) retains from earlier evaluations,
    /// plus an estimate for code compiled by `$eval`. Checked before and after every plan node,
    /// at every lambda call and before large single allocations (`D1014`); the arena also
    /// refuses to grow past it, so a single built-in cannot allocate far beyond it either.
    /// Without this limit, string results of built-ins are still capped at
    /// [`MAX_STRING_BYTES`] (`D1015`).
    pub max_arena_bytes: usize,
    /// Report breaches as `U1001` (the reference test runner's style) instead of `D1011`/`D1012`.
    /// A conformance-runner knob, not part of the supported API.
    #[doc(hidden)]
    pub u1001: bool,
    /// Longest expression text `$eval` compiles, in bytes (longer text gives `D3120`);
    /// 0 = [`MAX_EVAL_SOURCE_BYTES`]. Applies with or without the other limits and does not
    /// turn on the guards.
    pub max_eval_source_bytes: usize,
    /// Hard cap on the bytes the evaluation arena may take from the system allocator when
    /// [`max_arena_bytes`](Self::max_arena_bytes) is not set; 0 = [`MAX_EVAL_ARENA_BYTES`].
    /// Reaching it gives `D1014` instead of a process abort. Applies with or without the other
    /// limits and does not turn on the guards. The `D1014` for an allocation that reaches this
    /// cap (or `max_arena_bytes`) inside one step comes from catching the allocator's panic, so it
    /// needs `panic = "unwind"`: with `panic = "abort"` the process aborts instead.
    pub hard_arena_bytes: usize,
}

/// Default for [`Limits::max_eval_source_bytes`]: 1 MiB.
pub const MAX_EVAL_SOURCE_BYTES: usize = 1 << 20;

/// Default for [`Limits::hard_arena_bytes`]: 4 GiB on 64-bit targets, 1 GiB on 32-bit ones.
pub const MAX_EVAL_ARENA_BYTES: usize = if usize::BITS >= 64 { 1usize << 32 } else { 1usize << (usize::BITS - 2) };

impl Limits {
    /// No limits.
    pub const fn new() -> Self {
        Limits {
            max_depth: 0,
            timeout_ms: 0,
            max_sequence: 0,
            max_arena_bytes: 0,
            u1001: false,
            max_eval_source_bytes: 0,
            hard_arena_bytes: 0,
        }
    }
    /// A starting point for expressions or input from untrusted sources: 1 s of wall-clock
    /// time, nesting depth 1,000, 64 MiB of arena, ranges of at most 1,000,000 items and
    /// `$eval` text of at most 64 KiB. Adjust with the `with_*` methods. See `SECURITY.md` for
    /// what limits do and do not cover (compile the expression with
    /// [`CompileOptions::untrusted`](crate::CompileOptions::untrusted) to also cap its size).
    pub const fn untrusted() -> Self {
        Limits::new()
            .with_timeout_ms(1000)
            .with_max_depth(1000)
            .with_max_arena_bytes(64 << 20)
            .with_max_sequence(1_000_000)
            .with_max_eval_source_bytes(64 << 10)
    }
    /// Same limits with [`max_depth`](Self::max_depth) set.
    pub const fn with_max_depth(mut self, n: u32) -> Self {
        self.max_depth = n;
        self
    }
    /// Same limits with [`timeout_ms`](Self::timeout_ms) set.
    pub const fn with_timeout_ms(mut self, ms: u64) -> Self {
        self.timeout_ms = ms;
        self
    }
    /// Same limits with [`max_sequence`](Self::max_sequence) set.
    pub const fn with_max_sequence(mut self, n: usize) -> Self {
        self.max_sequence = n;
        self
    }
    /// Same limits with [`max_arena_bytes`](Self::max_arena_bytes) set.
    pub const fn with_max_arena_bytes(mut self, n: usize) -> Self {
        self.max_arena_bytes = n;
        self
    }
    /// Same limits with [`max_eval_source_bytes`](Self::max_eval_source_bytes) set.
    pub const fn with_max_eval_source_bytes(mut self, n: usize) -> Self {
        self.max_eval_source_bytes = n;
        self
    }
    /// Same limits with [`hard_arena_bytes`](Self::hard_arena_bytes) set.
    pub const fn with_hard_arena_bytes(mut self, n: usize) -> Self {
        self.hard_arena_bytes = n;
        self
    }
    /// The byte budget of the evaluation arena: `max_arena_bytes` when set, else the hard cap.
    pub(crate) fn arena_cap(&self) -> usize {
        if self.max_arena_bytes != 0 {
            self.max_arena_bytes
        } else if self.hard_arena_bytes != 0 {
            self.hard_arena_bytes
        } else {
            MAX_EVAL_ARENA_BYTES
        }
    }
    #[doc(hidden)]
    pub const fn with_u1001(mut self, on: bool) -> Self {
        self.u1001 = on;
        self
    }
    /// True when a depth, time or arena-size limit is set (the guard code is compiled in only then).
    pub fn any(&self) -> bool {
        self.max_depth != 0 || self.timeout_ms != 0 || self.max_arena_bytes != 0
    }
}

/// Keeps compiled `$eval` expressions alive until the `Scratch` is reset. Each distinct entry
/// is kept once, however often it is evaluated.
#[derive(Default)]
pub(crate) struct KeepAlive {
    list: RefCell<Vec<Arc<dyn Any + Send + Sync>>>,
    seen: RefCell<std::collections::HashSet<usize>>,
}

impl KeepAlive {
    /// Keep `a` alive; `true` when it was not kept yet.
    pub(crate) fn keep(&self, a: Arc<dyn Any + Send + Sync>) -> bool {
        let key = Arc::as_ptr(&a) as *const () as usize;
        if self.seen.borrow_mut().insert(key) {
            self.list.borrow_mut().push(a);
            true
        } else {
            false
        }
    }
    /// Release everything (between evaluations).
    pub(crate) fn clear(&mut self) {
        self.list.get_mut().clear();
        self.seen.get_mut().clear();
    }
}

/// A pending tail call (see `Ctx::pending_tail`): the call's compiled code (a
/// `compile::call::LambdaCode::Thunk` of the running expression, for its name and position),
/// the function to call and its arguments, already evaluated (`n <= 8` of them in `args`, more
/// in `Ctx::pending_spill`).
#[derive(Clone, Copy)]
pub(crate) struct PendingTail<'a> {
    pub(crate) code: *const (),
    pub(crate) f: Value<'a>,
    pub(crate) n: usize,
    pub(crate) args: [Value<'a>; 8],
}

/// Per-evaluation context. Only the evaluator creates one (native functions receive `&mut Ctx`);
/// its internal state is crate-private because function values cache frames per evaluation.
///
/// A `Ctx` is neither `Send` nor `Sync`: it stays on the thread of its evaluation, so a function
/// value is never called from another thread. A native that hands it to another thread does not
/// compile:
///
/// ```compile_fail,E0277
/// use jsonata2rust::{api::Ctx, error::Result, Value};
/// fn native<'x>(ctx: &mut Ctx<'x>, _args: &[Value<'x>]) -> Result<Value<'x>> {
///     std::thread::scope(|s| {
///         s.spawn(move || ctx.now());
///     });
///     Ok(Value::Null)
/// }
/// ```
pub struct Ctx<'a> {
    /// The evaluation arena all values are allocated in.
    pub arena: &'a Arena,
    /// Shared interner / shape storage (crate-private: build objects with
    /// [`Ctx::object_from_pairs`]).
    pub(crate) engine: &'a EngineInner,
    /// Owning handle of `engine` (needed by `$eval` to compile at run time).
    pub(crate) engine_arc: Option<&'a Arc<EngineInner>>,
    /// Compiler state: nesting of node evaluations (only maintained when limits are on).
    pub(crate) depth: u32,
    /// Compiler state: nesting of lambda calls (native stack protection).
    pub(crate) call_depth: u32,
    /// Lowest address of the evaluating thread's stack (0 when unknown).
    pub(crate) stack_low: usize,
    /// Limits the expression was compiled with.
    pub(crate) limits: Limits,
    /// Start of the evaluation (only recorded when a time limit is set).
    pub(crate) started: Option<Instant>,
    /// Call-site context item / frame of the native call being made (read by `$eval`).
    pub(crate) eval_input: Value<'a>,
    /// Variable frame of the native call being made (read by `$eval`).
    pub(crate) eval_env: Option<&'a Frame<'a>>,
    /// Static scope of the native call being made (read by `$eval`).
    pub(crate) eval_scope: Option<&'a crate::analysis::EvalScope>,
    /// Keeps run-time compiled (`$eval`) expressions alive until the scratch is reset.
    pub(crate) keepalive: Option<&'a KeepAlive>,
    /// Milliseconds since the Unix epoch, captured once per evaluation (`$now()` / `$millis()`
    /// read it through [`Ctx::now`]). `0` = not read yet: the clock is only queried when an
    /// expression asks for it, so evaluations that never do pay nothing.
    pub now_ms: std::cell::Cell<i64>,
    /// Calls a function value with arguments.
    pub(crate) call_hook: CallHook<'a>,
    /// Finds the direct check of a comparator lambda (installed by the compiler).
    pub(crate) cmp_hook: CmpHook<'a>,
    /// The comparator of the `$sort` that is running, when it has a direct check.
    pub(crate) fast_cmp: Option<FastCmp>,
    /// An expression run by this evaluation (the main one or a `$eval`) may contain the lexer's
    /// lone-surrogate marker U+FDD0 (`lexer::may_have_lone_surrogate`); only then do the URL
    /// encoders treat U+FDD0 as malformed.
    pub(crate) lone_surrogates: bool,
    /// Estimated bytes of code compiled by `$eval` in this evaluation (system heap, kept alive by
    /// the `Scratch`), counted against `Limits::max_arena_bytes`.
    pub(crate) extra_bytes: usize,
    /// Nesting of `$eval` calls.
    pub(crate) eval_depth: u32,
    /// State of this evaluation's `$random` / `$shuffle` generator (0 = not seeded yet).
    pub(crate) rng: std::cell::Cell<u64>,
    /// A tail call returned as `compile::call::PENDING_TAIL` and not yet run by its trampoline
    /// (no thunk closure is allocated per tail call).
    pub(crate) pending_tail: Option<PendingTail<'a>>,
    /// The arguments of a pending tail call with more than 8 of them.
    pub(crate) pending_spill: Vec<Value<'a>>,
    /// `Ctx` must stay `!Send + !Sync`: the `unsafe impl Sync` of compiled closures
    /// (`compile::call::Closure`, whose reusable frame sits in `Cell`s) relies on no closure being
    /// called from two threads, and calling one needs a `&mut Ctx`.
    _not_send: std::marker::PhantomData<*const ()>,
}

impl<'a> Ctx<'a> {
    /// New context with the default call hook; captures the clock now.
    #[cfg(test)]
    pub(crate) fn new(arena: &'a Arena, engine: &'a EngineInner) -> Self {
        Ctx::with_hook(arena, engine, clock_now_ms(), default_call)
    }
    /// New context with an explicit call hook and clock value.
    pub(crate) fn with_hook(arena: &'a Arena, engine: &'a EngineInner, now_ms: i64, call_hook: CallHook<'a>) -> Self {
        Ctx {
            arena,
            engine,
            engine_arc: None,
            depth: 0,
            call_depth: 0,
            stack_low: 0,
            limits: Limits::default(),
            started: None,
            eval_input: Value::Undefined,
            eval_env: None,
            eval_scope: None,
            keepalive: None,
            now_ms: std::cell::Cell::new(now_ms),
            call_hook,
            cmp_hook: no_cmp,
            fast_cmp: None,
            lone_surrogates: false,
            extra_bytes: 0,
            eval_depth: 0,
            rng: std::cell::Cell::new(0),
            pending_tail: None,
            pending_spill: Vec::new(),
            _not_send: std::marker::PhantomData,
        }
    }
    /// The evaluation's clock value (ms since the epoch): read on first use, then fixed.
    #[inline]
    pub fn now(&self) -> i64 {
        let v = self.now_ms.get();
        if v != 0 {
            return v;
        }
        let n = clock_now_ms().max(1);
        self.now_ms.set(n);
        n
    }
    /// An object value from `(key, value)` pairs in the given order (for native functions).
    /// `Undefined` values are skipped, as in JSONata object construction; a duplicate key keeps
    /// its first position and its last value.
    pub fn object_from_pairs(&self, pairs: &[(&str, Value<'a>)]) -> Value<'a> {
        self.arena.object_from_pairs(self.engine, pairs)
    }
    /// Call a function value (what `$map`, `$filter`, ... use for their callbacks).
    #[inline]
    pub fn call(&mut self, func: Value<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
        (self.call_hook)(self, func, args)
    }
}

/// Current wall-clock time in ms since the epoch.
pub fn clock_now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Default function-call implementation: dispatches builtins, lambdas and partial applications.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn default_call<'a>(ctx: &mut Ctx<'a>, func: Value<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    match func {
        Value::Function(f) => match f {
            FuncData::Native(n) => (n.call)(ctx, args),
            FuncData::Lambda(l) => (l.call)(l, ctx, args),
            FuncData::Partial { target, args: bound } => {
                if ctx.stack_low_now() {
                    return Err(crate::error::JsonataError::with_args("D1011", 0, &[("value", 0.0.into())]).boxed());
                }
                let mut it = args.iter();
                let mut merged = ctx.arena.vec_with_capacity(bound.len());
                for b in bound.iter() {
                    if crate::runtime::lambda::is_hole(*b) {
                        merged.push(it.next().copied().unwrap_or(Value::Undefined));
                    } else {
                        merged.push(*b);
                    }
                }
                let merged = merged.into_bump_slice();
                (ctx.call_hook)(ctx, *target, merged)
            }
        },
        _ => Err(crate::runtime::err("T1006", "Attempted to invoke a non-function")),
    }
}

/// Lowest address of the current thread's stack, if the platform can tell (0 otherwise).
pub fn current_stack_low() -> usize {
    current_stack_bounds().0
}

/// `(low, high)` addresses of the current thread's stack as the OS reports them, or `(0, 0)`
/// where the platform cannot tell (then the stack guard assumes a fixed budget, see
/// `runtime::stack`). Under Miri, which cannot call the OS queries (`pthread_getattr_np` and the
/// others are unsupported foreign functions there), the fallback is used on every platform.
pub fn current_stack_bounds() -> (usize, usize) {
    // `GetCurrentThreadStackLimits` needs Windows 8; the `*-win7-*` targets use the fallback
    #[cfg(all(windows, not(target_vendor = "win7"), not(miri)))]
    {
        extern "system" {
            fn GetCurrentThreadStackLimits(low: *mut usize, high: *mut usize);
        }
        let (mut lo, mut hi) = (0usize, 0usize);
        // SAFETY: plain query of the calling thread's (or running fiber's) stack bounds into two
        // local out-parameters (Windows 8+).
        unsafe { GetCurrentThreadStackLimits(&mut lo, &mut hi) };
        return (lo, hi);
    }
    #[cfg(all(any(target_os = "linux", target_os = "android"), not(miri)))]
    {
        use std::os::raw::{c_int, c_void};
        extern "C" {
            fn pthread_self() -> usize;
            fn pthread_getattr_np(t: usize, attr: *mut [u64; 8]) -> c_int;
            fn pthread_attr_getstack(attr: *const [u64; 8], addr: *mut *mut c_void, size: *mut usize) -> c_int;
            fn pthread_attr_destroy(attr: *mut [u64; 8]) -> c_int;
        }
        // SAFETY: glibc calls on a zeroed attribute buffer (64 bytes >= sizeof(pthread_attr_t)).
        unsafe {
            let mut attr = [0u64; 8];
            if pthread_getattr_np(pthread_self(), &mut attr) != 0 {
                return (0, 0);
            }
            let (mut addr, mut size) = (std::ptr::null_mut::<c_void>(), 0usize);
            let r = pthread_attr_getstack(&attr, &mut addr, &mut size);
            pthread_attr_destroy(&mut attr);
            return if r == 0 { (addr as usize, (addr as usize).saturating_add(size)) } else { (0, 0) };
        }
    }
    // The BSDs report the stack through `pthread_attr_get_np` on an initialised
    // attribute object (`pthread_attr_t` is a pointer there; the buffer is larger than needed).
    // Not compiled on these targets in this repository's CI.
    #[cfg(all(any(target_os = "freebsd", target_os = "dragonfly", target_os = "netbsd"), not(miri)))]
    {
        use std::os::raw::{c_int, c_void};
        extern "C" {
            fn pthread_self() -> usize;
            fn pthread_attr_init(attr: *mut [u64; 8]) -> c_int;
            fn pthread_attr_get_np(t: usize, attr: *mut [u64; 8]) -> c_int;
            fn pthread_attr_getstack(attr: *const [u64; 8], addr: *mut *mut c_void, size: *mut usize) -> c_int;
            fn pthread_attr_destroy(attr: *mut [u64; 8]) -> c_int;
        }
        // SAFETY: POSIX calls on a zeroed attribute buffer that `pthread_attr_init` initialises
        // (64 bytes >= sizeof(pthread_attr_t) on these targets) and `pthread_attr_destroy` frees.
        unsafe {
            let mut attr = [0u64; 8];
            if pthread_attr_init(&mut attr) != 0 {
                return (0, 0);
            }
            let ok = pthread_attr_get_np(pthread_self(), &mut attr) == 0;
            let (mut addr, mut size) = (std::ptr::null_mut::<c_void>(), 0usize);
            let r = if ok { pthread_attr_getstack(&attr, &mut addr, &mut size) } else { -1 };
            pthread_attr_destroy(&mut attr);
            return if r == 0 { (addr as usize, (addr as usize).saturating_add(size)) } else { (0, 0) };
        }
    }
    #[cfg(all(target_os = "macos", not(miri)))]
    {
        extern "C" {
            fn pthread_self() -> usize;
            fn pthread_get_stackaddr_np(t: usize) -> *mut u8;
            fn pthread_get_stacksize_np(t: usize) -> usize;
        }
        // SAFETY: plain queries of the calling thread; the address is the stack's high end.
        unsafe {
            let t = pthread_self();
            let high = pthread_get_stackaddr_np(t) as usize;
            return (high.saturating_sub(pthread_get_stacksize_np(t)), high);
        }
    }
    #[allow(unreachable_code)]
    (0, 0)
}

/// Stack headroom kept free for built-ins and the code that runs between lambda calls.
pub const STACK_RESERVE: usize = 192 * 1024;

impl<'a> Ctx<'a> {
    /// True when less than [`STACK_RESERVE`] bytes of native stack remain (never when unknown).
    #[inline]
    pub fn stack_low_now(&self) -> bool {
        if self.stack_low == 0 {
            return false;
        }
        let marker = 0u8;
        let here = &marker as *const u8 as usize;
        here < self.stack_low + STACK_RESERVE
    }

    /// `D1014` when the evaluation has an arena limit (`Limits::max_arena_bytes`) and allocating
    /// `bytes` more would exceed it. Called *before* a single large allocation (ranges, padding,
    /// joins), so one step cannot allocate far past the limit before the node guard sees it.
    #[inline]
    pub fn check_alloc(&self, bytes: usize) -> Result<()> {
        let max = self.limits.max_arena_bytes;
        if max != 0 && self.used_bytes().saturating_add(bytes) > max {
            return Err(crate::error::JsonataError::with_args(
                "D1014",
                0,
                &[("value", crate::error::Arg::Num(max as f64))],
            )
            .boxed());
        }
        Ok(())
    }

    /// `D1012` (or `U1001`, see [`Limits`]) when the evaluation has a time limit
    /// (`Limits::timeout_ms`) and it has run out. Built-ins call it inside long native loops
    /// (regex match loops, `$distinct`), which the node and lambda-call guards do not see.
    #[inline]
    pub(crate) fn check_time(&mut self) -> Result<()> {
        if self.limits.timeout_ms == 0 {
            return Ok(());
        }
        let started = *self.started.get_or_insert_with(Instant::now);
        if started.elapsed().as_millis() as u64 > self.limits.timeout_ms {
            return Err(crate::compile::guard_err(&self.limits, false));
        }
        Ok(())
    }

    /// Size guard of a string a built-in is about to build (`$pad`, `$join`, `$replace`,
    /// `$string`, date/time and number formatting): `D1015` above [`MAX_STRING_BYTES`],
    /// `D1014` above the arena limit (`Limits::max_arena_bytes`). Called *before* the string
    /// is allocated (or, for results built incrementally, as it grows), so a single call cannot
    /// exhaust memory.
    #[inline]
    pub(crate) fn check_output(&self, bytes: usize, fname: &str) -> Result<()> {
        if bytes > MAX_STRING_BYTES {
            return Err(output_too_large(fname));
        }
        self.check_alloc(bytes)
    }

    /// How many bytes a string result may still grow to before [`check_output`](Self::check_output)
    /// fails (for results built incrementally).
    #[inline]
    pub(crate) fn output_budget(&self) -> usize {
        let max = self.limits.max_arena_bytes;
        if max == 0 {
            MAX_STRING_BYTES
        } else {
            MAX_STRING_BYTES.min(max.saturating_sub(self.used_bytes()))
        }
    }

    /// Bytes this evaluation has used so far: its arena use (not capacity retained by the
    /// `Scratch`) plus the estimate for `$eval` code.
    #[inline]
    pub(crate) fn used_bytes(&self) -> usize {
        self.arena.used_bytes().saturating_add(self.extra_bytes)
    }

    /// `D1014` with the evaluation's arena budget as the value.
    #[cold]
    pub(crate) fn arena_err(&self) -> Box<crate::error::JsonataError> {
        crate::error::JsonataError::with_args(
            "D1014",
            0,
            &[("value", crate::error::Arg::Num(self.limits.arena_cap() as f64))],
        )
        .boxed()
    }
}

/// Largest string (in UTF-8 bytes) a built-in function builds: 512 MiB, the order of magnitude
/// of JavaScript's maximum string length (2^29 - 24 UTF-16 units in V8). Larger results raise
/// `D1015` before anything is allocated. Set `Limits::max_arena_bytes` for a lower bound.
pub const MAX_STRING_BYTES: usize = 1 << 29;

/// The `D1015` error: the result of `fname` would exceed [`MAX_STRING_BYTES`].
pub(crate) fn output_too_large(fname: &str) -> Box<crate::error::JsonataError> {
    if fname == "&" {
        return Box::new(crate::error::JsonataError {
            code: "D1015".into(),
            position: 0,
            token: Some("&".into()),
            value: Some(MAX_STRING_BYTES.to_string()),
            message: format!("The result of the & operator would exceed the maximum size of {MAX_STRING_BYTES} bytes"),
        });
    }
    crate::error::JsonataError::with_args(
        "D1015",
        0,
        &[("token", fname.into()), ("value", crate::error::Arg::Num(MAX_STRING_BYTES as f64))],
    )
    .boxed()
}
