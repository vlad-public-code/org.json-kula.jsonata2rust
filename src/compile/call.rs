//! Function calls: lambdas and closures, `apply` with signature validation and the tail-call
//! trampoline, partial application, `~>`, and transform (`|...|...|`).

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use crate::error::{Arg, JsonataError, Result};
use crate::ir::{self, CallPlan, LambdaPlan, Loc, ThunkPlan, TransformPlan};
use crate::runtime::ctx::Ctx;
use crate::runtime::lambda::signature::{builtin_signature, Signature};
use crate::runtime::lambda::Frame;
use crate::runtime::path::json_arg;
use crate::runtime::value::{flags, FuncData, LambdaData, NativeFn, Value};

use super::{code, extend, Code, Compiler, Fr};

/// Maximum nesting of lambda calls before the evaluator gives up (protects the native stack).
pub const MAX_CALL_DEPTH: u32 = 2800;

// ---------------------------------------------------------------------------------------------
// compiled lambda bodies and closure records
// ---------------------------------------------------------------------------------------------

pub struct TransformCode {
    pattern: Code,
    update: Code,
    delete: Option<Code>,
    clone_loc: Loc,
    clone_builtin: Option<Value<'static>>,
    update_pos: usize,
    delete_pos: usize,
    pos: usize,
    sig: Signature,
}

pub enum LambdaCode {
    User {
        nparams: usize,
        frame_slots: usize,
        body: Code,
        sig: Option<Signature>,
        /// the body cannot capture its frame, so a finished call's frame may serve the next call
        reuse_frame: bool,
        /// the body is `$a OP $b` / `$a.f OP $b.g` (a sort comparator): checked without a call
        cmp: Option<CmpSpec>,
    },
    Thunk {
        proc: Code,
        args: Vec<Code>,
        name: String,
        /// position of the tail call's procedure (errors of the call carry it)
        pos: usize,
    },
    /// A tail call whose procedure and arguments are already evaluated: the closure's frame holds
    /// `[procedure, args...]` (built by `thunk_code` when it evaluated them for its direct path)
    Ready {
        name: String,
        pos: usize,
    },
    Transform(Box<TransformCode>),
    /// `f ~> g`: the closure's frame holds `[f, g]`
    Chain,
    /// The tail call recorded in `Ctx::pending_tail` (see [`PENDING_TAIL`]).
    Pending,
}

static CHAIN: LambdaCode = LambdaCode::Chain;

static PENDING: LambdaCode = LambdaCode::Pending;
// shared by all threads: its `spare` / `busy` cells must never be written (see `unsafe impl Sync`)
static PENDING_CL: Closure = Closure {
    code: &PENDING as *const LambdaCode,
    env: std::ptr::null(),
    spare: std::cell::Cell::new(std::ptr::null()),
    busy: std::cell::Cell::new(false),
};
static PENDING_FD: FuncData<'static> =
    FuncData::Lambda(LambdaData { code: &PENDING_CL, call: closure_entry, captured: &[], arity: 0 });

/// The value a tail call returns instead of a freshly allocated thunk closure:
/// the tail call evaluates its callee and arguments where it stands (as every call does; the
/// frame of the running body is still live and, if reusable, marked busy) and records them in
/// `Ctx::pending_tail`; only the call itself is left to the trampoline, after the body's frame
/// is released. Sound because a tail call is the last thing its lambda body evaluates: the value
/// travels straight up to the `run_closure` of that body and from there to the trampoline
/// (`finish_trampoline`, or the `Pending` arm of `run_closure`) of the enclosing call, which takes
/// the record before anything else is evaluated; so at most one is pending at a time.
pub(crate) static PENDING_TAIL: Value<'static> = Value::Function(&PENDING_FD);

/// Record a tail call (callee and evaluated arguments) and return [`PENDING_TAIL`].
#[inline]
fn pend_tail<'a>(ctx: &mut Ctx<'a>, code: &LambdaCode, f: Value<'a>, argv: &[Value<'a>]) -> Value<'a> {
    debug_assert!(ctx.pending_tail.is_none(), "a tail call is already pending");
    let mut args = [Value::Undefined; 8];
    if argv.len() <= 8 {
        args[..argv.len()].copy_from_slice(argv);
    } else {
        ctx.pending_spill.clear();
        ctx.pending_spill.extend_from_slice(argv);
    }
    ctx.pending_tail =
        Some(crate::runtime::ctx::PendingTail { code: code as *const LambdaCode as *const (), f, n: argv.len(), args });
    PENDING_TAIL
}

/// Take the pending tail call: the record, its name and position, and the spilled arguments
/// (more than 8).
fn take_pending<'a, 'c>(
    ctx: &mut Ctx<'a>,
) -> (crate::runtime::ctx::PendingTail<'a>, &'c str, usize, Option<Vec<Value<'a>>>) {
    let p = ctx.pending_tail.take().expect("pending tail call");
    // SAFETY: recorded by `pend_tail` from a `LambdaCode` of the running expression, whose closure
    // tree outlives the evaluation.
    let LambdaCode::Thunk { name, pos, .. } = (unsafe { &*(p.code as *const LambdaCode) }) else {
        unreachable!("pending tail calls are thunks")
    };
    let spill = (p.n > 8).then(|| std::mem::take(&mut ctx.pending_spill));
    (p, name.as_str(), *pos, spill)
}

/// Record stored in `LambdaData::code`: which compiled code, and the defining frame.
pub struct Closure {
    code: *const LambdaCode,
    env: *const (),
    /// a frame of this closure's lambda that a finished call left behind (`reuse_frame`)
    spare: std::cell::Cell<*const ()>,
    /// the spare frame serves a running call (a recursive call must allocate its own)
    busy: std::cell::Cell<bool>,
}

// SAFETY: `Value` must be `Send + Sync` (constants of the closure tree are shared by all threads
// evaluating an `Expression`), so `LambdaData::code` requires `Send + Sync` of every record type.
// A `Closure` is nonetheless only ever touched by one thread:
// * it is allocated in the arena of one evaluation, and reachable only from values of that
//   evaluation, which borrow its `Scratch`; a `Scratch` is `Send` but not `Sync`, and every
//   `evaluate*` call takes it by `&mut`, so two threads never evaluate with the same arena;
// * the crate has no public API that calls a function value outside an evaluation (`Ctx` is only
//   created by the evaluator and handed to natives running in that same evaluation);
// * `code` points into the closure tree of the running `Expression` (or a `static`, or an `$eval`
//   entry kept alive by the `Scratch`), `env` into the same arena; both outlive the evaluation's
//   values. `spare` / `busy` (`Cell`s) are therefore never accessed concurrently.
// A new API that lets a function value escape an evaluation or be called from another thread
// would break this and must revisit this impl.
// Exception: the process-wide `static PENDING_CL` is shared by all threads. It is
// sound only because its `spare` / `busy` are never written (`run_closure` touches them only in
// the `User` arm; `PENDING_CL` is `Pending`): code that writes them for any closure must skip it.
unsafe impl Send for Closure {}
// SAFETY: see the `Send` impl above.
unsafe impl Sync for Closure {}

impl Closure {
    fn code<'c>(&self) -> &'c LambdaCode {
        // SAFETY: points into the closure tree of a live `Expression` (or a `static`).
        unsafe { &*self.code }
    }
    fn env<'a>(&self) -> Option<Fr<'a>> {
        if self.env.is_null() {
            None
        } else {
            // SAFETY: created from a frame of the same evaluation (`'a` is that evaluation).
            Some(unsafe { &*(self.env as *const Frame<'a>) })
        }
    }
}

fn make_closure<'a>(
    ctx: &Ctx<'a>,
    code: *const LambdaCode,
    arity: u16,
    input: Value<'a>,
    fr: Option<Fr<'a>>,
) -> Value<'a> {
    let b = ctx.arena.bump();
    let env = match fr {
        Some(f) => f as *const Frame<'a> as *const (),
        None => std::ptr::null(),
    };
    let cl: &'a Closure = b.alloc(Closure {
        code,
        env,
        spare: std::cell::Cell::new(std::ptr::null()),
        busy: std::cell::Cell::new(false),
    });
    let captured: &'a [Value<'a>] = b.alloc_slice_copy(&[input]);
    let fd = b.alloc(FuncData::Lambda(LambdaData { code: cl, call: closure_entry, captured, arity }));
    Value::Function(fd)
}

fn closure_entry<'x>(l: &LambdaData<'x>, ctx: &mut Ctx<'x>, args: &[Value<'x>]) -> Result<Value<'x>> {
    let cl = l.code.downcast_ref::<Closure>().expect("closure_entry on a foreign lambda");
    let input = l.captured.first().copied().unwrap_or(Value::Undefined);
    run_closure(ctx, cl, input, args)
}

fn depth_err() -> Box<JsonataError> {
    JsonataError::with_args("D1011", 0, &[("value", Arg::Num(MAX_CALL_DEPTH as f64))]).boxed()
}

fn run_closure<'a>(ctx: &mut Ctx<'a>, cl: &Closure, input: Value<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    match cl.code() {
        LambdaCode::User { nparams, frame_slots, body, reuse_frame, .. } => {
            if ctx.call_depth >= MAX_CALL_DEPTH || ctx.stack_low_now() {
                return Err(depth_err());
            }
            if ctx.limits.max_arena_bytes != 0 && ctx.used_bytes() > ctx.limits.max_arena_bytes {
                return Err(JsonataError::with_args(
                    "D1014",
                    0,
                    &[("value", Arg::Num(ctx.limits.max_arena_bytes as f64))],
                )
                .boxed());
            }
            // The frame of a lambda that cannot capture it is kept in the closure record and reused by
            // the next call (the callback of `$map`, `$sort`, `$reduce`, ... runs thousands of times).
            let cached = *reuse_frame && !cl.busy.get();
            let fr: Fr<'a> = if cached {
                let p = cl.spare.get();
                if p.is_null() {
                    let f = Frame::new_with_binds(ctx.arena, cl.env(), *frame_slots, *nparams);
                    cl.spare.set(f as *const Frame<'a> as *const ());
                    f
                } else {
                    // SAFETY: stored just above from a frame of this evaluation's arena (`'a`); the
                    // closure record lives in the same arena.
                    let f: Fr<'a> = unsafe { &*(p as *const Frame<'a>) };
                    f.reset_with_binds(*nparams);
                    f
                }
            } else {
                Frame::new_with_binds(ctx.arena, cl.env(), *frame_slots, *nparams)
            };
            if cached {
                cl.busy.set(true);
            }
            for i in 0..*nparams {
                if let Some(a) = args.get(i) {
                    fr.set(i, *a);
                }
            }
            ctx.call_depth += 1;
            let r = body(ctx, input, fr);
            ctx.call_depth -= 1;
            if cached {
                cl.busy.set(false);
            }
            r
        }
        LambdaCode::Thunk { proc, args: acodes, name, pos } => {
            let env = cl.env().expect("thunk frame");
            let f = proc(ctx, input, env)?;
            let mut ev = Vec::with_capacity(acodes.len());
            for a in acodes {
                ev.push(a(ctx, input, env)?);
            }
            apply(ctx, f, &ev, Value::Null, name).map_err(|e| fix_err(e, *pos, name))
        }
        LambdaCode::Pending => {
            let (p, name, pos, spill) = take_pending(ctx);
            let argv = spill.as_deref().unwrap_or(&p.args[..p.n.min(8)]);
            apply(ctx, p.f, argv, Value::Null, name).map_err(|e| fix_err(e, pos, name))
        }
        LambdaCode::Ready { name, pos } => {
            let env = cl.env().expect("ready-thunk frame");
            let ev: Vec<Value<'a>> = (1..env.len()).map(|i| env.get(i)).collect();
            apply(ctx, env.get(0), &ev, Value::Null, name).map_err(|e| fix_err(e, *pos, name))
        }
        LambdaCode::Transform(t) => run_transform(ctx, t, cl, args.first().copied().unwrap_or(Value::Undefined)),
        LambdaCode::Chain => {
            // compositions of compositions can be nested at run time
            if ctx.stack_low_now() {
                return Err(depth_err());
            }
            let env = cl.env().expect("chain frame");
            let (f, g) = (env.get(0), env.get(1));
            let x = args.first().copied().unwrap_or(Value::Undefined);
            let mid = apply(ctx, f, &[x], Value::Null, "")?;
            apply(ctx, g, &[mid], Value::Null, "")
        }
    }
}

// ---------------------------------------------------------------------------------------------
// signatures of natives
// ---------------------------------------------------------------------------------------------

type SigMap = RwLock<HashMap<usize, Option<&'static Signature>>>;
static NATIVE_SIGS: OnceLock<SigMap> = OnceLock::new();

fn sigs() -> &'static SigMap {
    NATIVE_SIGS.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Associate a signature (or none) with a registered native function.
pub fn register_native_sig(n: &'static NativeFn, sig: Option<&str>) -> Result<()> {
    let parsed = match sig {
        Some(s) if !s.is_empty() => Some(&*Box::leak(Box::new(Signature::parse(s)?))),
        _ => None,
    };
    sigs().write().unwrap_or_else(|e| e.into_inner()).insert(n as *const NativeFn as usize, parsed);
    Ok(())
}

/// The signature of a native: the one it was registered with, or, for a built-in itself
/// (identity, never the name: a host function bound under the name `sum` through
/// `Bindings::set_function` must not get `$sum`'s validation), the built-in's.
pub fn native_sig(n: &'static NativeFn) -> Option<&'static Signature> {
    let key = n as *const NativeFn as usize;
    if let Some(s) = sigs().read().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return *s;
    }
    // an unregistered host function has none (cached as such: one small entry per static address).
    // Parsed and leaked under the write lock, after checking again: threads that miss the cache at
    // the same time must not each leak a copy (the losers' copies would be unreachable; Miri's leak
    // check reported them in `tests/threads.rs`).
    let mut map = sigs().write().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = map.get(&key) {
        return *s;
    }
    let parsed = if is_builtin_fn(n) {
        builtin_signature(n.name).and_then(|s| Signature::parse(s).ok()).map(|s| &*Box::leak(Box::new(s)))
    } else {
        None
    };
    map.insert(key, parsed);
    parsed
}

/// `n` is one of the crate's own built-ins: in the name table (wrappers included) or in the
/// native list it was built from.
fn is_builtin_fn(n: &'static NativeFn) -> bool {
    super::eval::is_builtin(n) || crate::runtime::builtins::all().iter().any(|b| std::ptr::eq(*b, n))
}

/// Call a native function and check what it returned: an object must
/// belong to this evaluation's engine (shape ids and key symbols are per engine, so a host
/// native returning a value of another engine's `Document` would be read with the wrong field
/// mapping), and a NaN is made the canonical NaN (the evaluator's private NaN markers for
/// unbound variables and `?` placeholders cannot be forged). Shallow: values nested inside a
/// returned array or object are not checked (documented on `Engine::register_function`).
#[inline]
fn call_native<'a>(ctx: &mut Ctx<'a>, n: &NativeFn, args: &[Value<'a>]) -> Result<Value<'a>> {
    let r = (n.call)(ctx, args)?;
    match r {
        Value::Object(o) if o.shape.engine_id() != ctx.engine.id() => Err(foreign_value()),
        Value::Number(x) if x.is_nan() => Ok(Value::Number(f64::NAN)),
        _ => Ok(r),
    }
}

/// [`call_native`], or a direct call when `builtin` (the crate's own natives return checked values).
#[inline(always)]
fn call_known<'a>(builtin: bool, ctx: &mut Ctx<'a>, n: &NativeFn, args: &[Value<'a>]) -> Result<Value<'a>> {
    if builtin {
        (n.call)(ctx, args)
    } else {
        call_native(ctx, n, args)
    }
}

#[cold]
fn foreign_value() -> Box<JsonataError> {
    JsonataError::custom(
        "D1040",
        0,
        "A native function returned an object of a different Engine than the one evaluating",
    )
    .boxed()
}

// ---------------------------------------------------------------------------------------------
// apply
// ---------------------------------------------------------------------------------------------

fn non_function() -> Box<JsonataError> {
    JsonataError::with_args("T1006", 0, &[]).boxed()
}

fn unwrap_context<'a>(ctx: &Ctx<'a>, input: Value<'a>) -> Value<'a> {
    if input.is_array() && input.array_flags() & flags::OUTER != 0 && input.array_len() > 0 {
        input.array_get(0, ctx.arena)
    } else {
        input
    }
}

fn call_raw<'a>(ctx: &mut Ctx<'a>, f: Value<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    match f {
        Value::Function(fd) => match fd {
            FuncData::Native(n) => call_native(ctx, n, args),
            FuncData::Lambda(l) => (l.call)(l, ctx, args),
            FuncData::Partial { target, args: bound } => {
                // partials of partials can be nested at run time
                if ctx.stack_low_now() {
                    return Err(super::stack_err());
                }
                let merged = merge_partial(bound, args);
                call_raw(ctx, *target, &merged)
            }
        },
        _ => Err(non_function()),
    }
}

fn merge_partial<'a>(bound: &[Value<'a>], args: &[Value<'a>]) -> Vec<Value<'a>> {
    let mut it = args.iter();
    let mut merged = Vec::with_capacity(bound.len());
    for b in bound {
        if crate::runtime::lambda::is_hole(*b) {
            merged.push(it.next().copied().unwrap_or(Value::Undefined));
        } else {
            merged.push(*b);
        }
    }
    merged
}

fn apply_inner<'a>(
    ctx: &mut Ctx<'a>,
    f: Value<'a>,
    args: &[Value<'a>],
    input: Value<'a>,
    token: &str,
) -> Result<Value<'a>> {
    match f {
        Value::Function(fd) => match fd {
            FuncData::Native(n) => {
                let tok = if token.is_empty() { n.name } else { token };
                match native_sig(n) {
                    Some(sig) if sig.accepts_as_is(ctx, args) => call_native(ctx, n, args),
                    Some(sig) if sig.accepts_padded(ctx, args).is_some() => {
                        let mut padded = [Value::Undefined; 8];
                        padded[..args.len()].copy_from_slice(args);
                        call_native(ctx, n, &padded[..sig.param_count()])
                    }
                    Some(sig) => {
                        let c = unwrap_context(ctx, input);
                        let v = sig.validate_fast(ctx, args, c, tok)?;
                        call_native(ctx, n, &v)
                    }
                    None => call_native(ctx, n, args),
                }
            }
            FuncData::Lambda(l) => match l.code.downcast_ref::<Closure>() {
                Some(cl) => {
                    let cinput = l.captured.first().copied().unwrap_or(Value::Undefined);
                    let sig = match cl.code() {
                        LambdaCode::User { sig: Some(s), .. } => Some(s),
                        LambdaCode::Transform(t) => Some(&t.sig),
                        _ => None,
                    };
                    match sig {
                        Some(s) => {
                            let c = unwrap_context(ctx, input);
                            let v = s.validate_fast(ctx, args, c, token)?;
                            run_closure(ctx, cl, cinput, &v)
                        }
                        None => run_closure(ctx, cl, cinput, args),
                    }
                }
                None => (l.call)(l, ctx, args),
            },
            FuncData::Partial { target, args: bound } => {
                if ctx.stack_low_now() {
                    return Err(super::stack_err());
                }
                let merged = merge_partial(bound, args);
                call_raw(ctx, *target, &merged)
            }
        },
        Value::Regex(re) => {
            crate::runtime::builtins::string::regex_match(ctx, re, args.first().copied().unwrap_or(Value::Undefined))
        }
        _ => Err(non_function()),
    }
}

/// The closure whose reusable frame a pending tail call evaluates its operands in, if any.
fn as_thunk<'a>(v: Value<'a>) -> Option<(&'a Closure, Value<'a>)> {
    if let Value::Function(FuncData::Lambda(l)) = v {
        if let Some(cl) = l.code.downcast_ref::<Closure>() {
            if matches!(cl.code(), LambdaCode::Thunk { .. } | LambdaCode::Ready { .. } | LambdaCode::Pending) {
                return Some((cl, l.captured.first().copied().unwrap_or(Value::Undefined)));
            }
        }
    }
    None
}

/// Call a function value (jsonata `apply`): validates the signature, runs it, and keeps
/// trampolining while the result is a tail-call thunk.
pub fn apply<'a>(
    ctx: &mut Ctx<'a>,
    f: Value<'a>,
    args: &[Value<'a>],
    input: Value<'a>,
    token: &str,
) -> Result<Value<'a>> {
    let result = apply_inner(ctx, f, args, input, token)?;
    finish_trampoline(ctx, result, input, token)
}

fn finish_trampoline<'a>(ctx: &mut Ctx<'a>, first: Value<'a>, input: Value<'a>, token: &str) -> Result<Value<'a>> {
    let mut result = first;
    while let Some((cl, tinput)) = as_thunk(result) {
        match cl.code() {
            // a pending tail call (the usual case)
            LambdaCode::Pending => {
                let (p, name, pos, spill) = take_pending(ctx);
                let tok = if name.is_empty() { token } else { name };
                let argv = spill.as_deref().unwrap_or(&p.args[..p.n.min(8)]);
                result = apply_inner(ctx, p.f, argv, input, tok).map_err(|e| fix_err(e, pos, tok))?;
            }
            LambdaCode::Thunk { proc, args: acodes, name, pos } => {
                let env = cl.env().unwrap_or_else(|| unreachable!("thunk frame"));
                let tok = if name.is_empty() { token } else { name.as_str() };
                let next = proc(ctx, tinput, env)?;
                let mut ev = Vec::with_capacity(acodes.len());
                for a in acodes {
                    ev.push(a(ctx, tinput, env)?);
                }
                result = apply_inner(ctx, next, &ev, input, tok).map_err(|e| fix_err(e, *pos, tok))?;
            }
            LambdaCode::Ready { name, pos } => {
                let env = cl.env().expect("ready-thunk frame");
                let tok = if name.is_empty() { token } else { name.as_str() };
                let mut buf = [Value::Undefined; 8];
                let n = env.len() - 1;
                for (i, b) in buf.iter_mut().enumerate().take(n) {
                    *b = env.get(i + 1);
                }
                result = apply_inner(ctx, env.get(0), &buf[..n], input, tok).map_err(|e| fix_err(e, *pos, tok))?;
            }
            _ => unreachable!("as_thunk returns thunks only"),
        }
    }
    Ok(result)
}

/// The call hook installed in every evaluation context (`Ctx::call` goes through it).
pub fn hook<'a>(ctx: &mut Ctx<'a>, f: Value<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    // Fast path for the callbacks of `$map`, `$filter`, `$reduce`, `$sort`: a user lambda without
    // a signature whose result is not a tail-call thunk needs no validation and no trampoline.
    if let Value::Function(FuncData::Lambda(l)) = f {
        if let Some(cl) = l.code.downcast_ref::<Closure>() {
            if let LambdaCode::User { sig: None, .. } = cl.code() {
                let cinput = l.captured.first().copied().unwrap_or(Value::Undefined);
                let r = run_closure(ctx, cl, cinput, args)?;
                if !r.is_function() {
                    return Ok(r);
                }
                // a function result may be a thunk: continue through the trampoline
                return finish_trampoline(ctx, r, Value::Null, "");
            }
        }
    }
    apply(ctx, f, args, Value::Null, "")
}

fn fix_err(mut e: Box<JsonataError>, pos: usize, token: &str) -> Box<JsonataError> {
    if e.position == 0 {
        e.position = pos;
    }
    if e.token.is_none() && !token.is_empty() {
        e.token = Some(token.to_string());
    }
    e
}

// ---------------------------------------------------------------------------------------------
// call nodes
// ---------------------------------------------------------------------------------------------

struct CallCode {
    proc: Code,
    /// a statically known built-in as the callee: its function value and the global-frame slot that
    /// may shadow it (`u32::MAX` = none); read inline instead of through `proc`
    builtin_proc: Option<(Value<'static>, &'static NativeFn, u32, u32)>,
    /// arguments, with constants, variables and plain field names read inline (see `Operand`)
    args: Vec<super::ops::Operand>,
    hint: Option<Code>,
    name: String,
    pos: usize,
    eval_scope: Option<Arc<crate::analysis::EvalScope>>,
    /// the built-in this site calls when it is not shadowed, with its signature resolved now
    known: Option<(&'static NativeFn, Option<&'static Signature>)>,
    /// `known` is one of the crate's built-ins: its results need no check (see `call_native`)
    known_builtin: bool,
    /// single-loop version of an aggregate over a variable (SPEC D9), used when `known` is called
    fused: Option<super::fuse::Fused>,
    #[cfg(feature = "cranelift")]
    hof: Option<super::fuse::FusedHof>,
}

impl CallCode {
    fn build(c: &Compiler, plan: &CallPlan) -> Result<CallCode> {
        // `$count` / `$exists` sites may compile their filter predicate twice (see `fused_call`)
        let agg_site = matches!(&plan.proc.kind, ir::Kind::Builtin { f, .. } if matches!(f.name, "count" | "exists"));
        if agg_site {
            c.fuse_nesting.set(c.fuse_nesting.get() + 1);
        }
        let r = Self::build_inner(c, plan);
        if agg_site {
            c.fuse_nesting.set(c.fuse_nesting.get() - 1);
        }
        r
    }

    fn build_inner(c: &Compiler, plan: &CallPlan) -> Result<CallCode> {
        let mut args = Vec::with_capacity(plan.args.len());
        for a in &plan.args {
            args.push(c.operand(a)?);
        }
        Ok(CallCode {
            proc: c.node(&plan.proc)?,
            builtin_proc: match &plan.proc.kind {
                ir::Kind::Builtin { f, hops, slot } if c.fast => Some((c.pool.func(f), *f, *hops, *slot)),
                _ => None,
            },
            args,
            hint: match &plan.hint {
                Some(h) => Some(c.node(h)?),
                None => None,
            },
            name: plan.name.clone(),
            pos: plan.pos,
            eval_scope: plan.eval_scope.clone(),
            known: match &plan.proc.kind {
                ir::Kind::Builtin { f, .. } => Some((*f, native_sig(f))),
                _ => None,
            },
            known_builtin: matches!(&plan.proc.kind, ir::Kind::Builtin { f, .. } if is_builtin_fn(f)),
            fused: match &plan.proc.kind {
                ir::Kind::Builtin { f, .. } if plan.eval_scope.is_none() => c.fused_call(f, &plan.args)?,
                _ => None,
            },
            #[cfg(feature = "cranelift")]
            hof: match &plan.proc.kind {
                ir::Kind::Builtin { f, .. } if plan.eval_scope.is_none() => c.fused_hof(f, &plan.args),
                _ => None,
            },
        })
    }

    fn run<'a>(&self, ctx: &mut Ctx<'a>, input: Value<'a>, fr: Fr<'a>, lead: Option<Value<'a>>) -> Result<Value<'a>> {
        if ctx.stack_low_now() {
            return Err(super::stack_err());
        }
        let p = match &self.builtin_proc {
            Some((v, f, hops, slot)) => super::builtin_value(*v, f, *hops, *slot, fr),
            None => (self.proc)(ctx, input, fr)?,
        };
        if p.is_undefined() {
            if let Some(h) = &self.hint {
                if !h(ctx, input, fr)?.is_undefined() {
                    return Err(
                        JsonataError::with_args("T1005", self.pos, &[("token", Arg::Str(self.name.clone()))]).boxed()
                    );
                }
            }
        }
        if let (Some(fz), Some((kn, _)), Value::Function(FuncData::Native(n)), None) =
            (&self.fused, &self.known, p, lead)
        {
            if std::ptr::eq(*kn, *n) {
                if let Some(r) = fz.try_run(ctx, input, fr)? {
                    return Ok(r);
                }
            }
        }
        const STACK_ARGS: usize = 8;
        let nargs = self.args.len() + lead.is_some() as usize;
        let mut buf = [Value::Undefined; STACK_ARGS];
        let mut spill: Vec<Value<'a>> = Vec::new();
        {
            let mut n = 0usize;
            let mut put = |v: Value<'a>| {
                if nargs <= STACK_ARGS {
                    buf[n] = v;
                    n += 1;
                } else {
                    spill.push(v);
                }
            };
            if let Some(l) = lead {
                put(l);
            }
            for a in &self.args {
                put(a.get(ctx, input, fr)?);
            }
        }
        let args: &[Value<'a>] = if nargs <= STACK_ARGS { &buf[..nargs] } else { &spill };
        if let Some(es) = &self.eval_scope {
            return self.dispatch_eval(es, ctx, input, fr, lead, p, args);
        }
        self.dispatch(ctx, input, fr, lead, p, args)
    }

    /// [`dispatch`](Self::dispatch) at a call site that may reach `$eval`: kept out of line so the
    /// common path inlines `dispatch` once (perf-log 7th entry).
    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn dispatch_eval<'a>(
        &self,
        es: &Arc<crate::analysis::EvalScope>,
        ctx: &mut Ctx<'a>,
        input: Value<'a>,
        fr: Fr<'a>,
        lead: Option<Value<'a>>,
        p: Value<'a>,
        args: &[Value<'a>],
    ) -> Result<Value<'a>> {
        // `$eval` reads the call site's scope, frame and context item; restored afterwards so a
        // later `$eval` reached another way never sees this call site's state
        let saved = (ctx.eval_input, ctx.eval_env, ctx.eval_scope);
        ctx.eval_input = input;
        ctx.eval_env = Some(fr);
        // SAFETY: the snapshot is owned by this closure tree, which outlives the evaluation.
        ctx.eval_scope = Some(unsafe { extend(&**es) });
        let r = self.dispatch(ctx, input, fr, lead, p, args);
        (ctx.eval_input, ctx.eval_env, ctx.eval_scope) = saved;
        r
    }

    /// Call the statically known native `n`: built-ins directly, host functions with the
    /// result check of [`call_native`].
    #[inline(always)]
    fn call_known<'a>(&self, ctx: &mut Ctx<'a>, n: &NativeFn, args: &[Value<'a>]) -> Result<Value<'a>> {
        call_known(self.known_builtin, ctx, n, args)
    }

    #[inline(always)]
    fn dispatch<'a>(
        &self,
        ctx: &mut Ctx<'a>,
        input: Value<'a>,
        fr: Fr<'a>,
        lead: Option<Value<'a>>,
        p: Value<'a>,
        args: &[Value<'a>],
    ) -> Result<Value<'a>> {
        #[cfg(not(feature = "cranelift"))]
        let _ = (fr, lead);
        if let (Some((kn, ksig)), Value::Function(FuncData::Native(n))) = (&self.known, p) {
            if std::ptr::eq(*kn, *n) {
                // statically resolved built-in: no signature-table lookup per call
                // a native kernel for `$map` / `$filter` / `$reduce` replaces the call only once the
                // arguments passed the signature as they are (no T0410 case can reach it)
                #[cfg(feature = "cranelift")]
                macro_rules! try_hof {
                    () => {
                        if let (Some(h), None) = (&self.hof, lead) {
                            if let Some(r) = h.try_run(ctx, fr, args) {
                                return Ok(r);
                            }
                        }
                    };
                }
                #[cfg(not(feature = "cranelift"))]
                macro_rules! try_hof {
                    () => {};
                }
                let r = match ksig {
                    Some(sig) if sig.accepts_as_is(ctx, args) => {
                        try_hof!();
                        self.call_known(ctx, n, args)
                    }
                    Some(sig) if sig.accepts_padded(ctx, args).is_some() => {
                        try_hof!();
                        let mut padded = [Value::Undefined; 8];
                        padded[..args.len()].copy_from_slice(args);
                        self.call_known(ctx, n, &padded[..sig.param_count()])
                    }
                    Some(sig) => {
                        let tok = if self.name.is_empty() { n.name } else { self.name.as_str() };
                        let c = unwrap_context(ctx, input);
                        sig.validate_fast(ctx, args, c, tok).and_then(|v| self.call_known(ctx, n, &v))
                    }
                    None => self.call_known(ctx, n, args),
                };
                let r = r.map_err(|e| fix_err(e, self.pos, &self.name))?;
                if !r.is_function() {
                    return Ok(r);
                }
                return finish_trampoline(ctx, r, input, &self.name).map_err(|e| fix_err(e, self.pos, &self.name));
            }
        }
        apply(ctx, p, args, input, &self.name).map_err(|e| fix_err(e, self.pos, &self.name))
    }
}

pub fn call_code(c: &Compiler, plan: &CallPlan) -> Result<Code> {
    if let Some(cc) = contains_code(c, plan)? {
        return Ok(cc);
    }
    let cc = CallCode::build(c, plan)?;
    Ok(code(move |ctx, input, fr| cc.run(ctx, input, fr, None)))
}

/// `$contains(x, "text")` / `$contains(x, /re/)` calling the built-in itself (perf-log, ninth
/// entry): a string subject with a string or regex token is answered inline with the value the
/// call computes (the signature accepts these as they are, and `fn_contains` returns
/// `str::contains` / whether the regex matches anywhere). Anything else (another value type, a
/// binding that shadows `$contains`, a regex engine error, a low stack) runs the full call, which
/// evaluates the arguments again: they are restricted to pure reads (constants, variables, the
/// context item, a plain field, a regex literal), so that is unobservable. Not under limits (the
/// argument nodes would lose their guards).
fn contains_code(c: &Compiler, plan: &CallPlan) -> Result<Option<Code>> {
    use super::ops::Operand;
    if !c.fast || c.limits.any() || plan.eval_scope.is_some() || plan.args.len() != 2 {
        return Ok(None);
    }
    let ir::Kind::Builtin { f, hops, slot } = &plan.proc.kind else { return Ok(None) };
    if f.name != "contains" || !super::eval::is_builtin(f) || *slot == ir::SHADOW_BY_NAME {
        return Ok(None);
    }
    let a0 = c.operand(&plan.args[0])?;
    if matches!(a0, Operand::Code(_)) {
        return Ok(None);
    }
    let t = &plan.args[1];
    let a1 = match &t.kind {
        ir::Kind::Regex { .. } if t.preds.is_empty() && t.group.is_none() && !t.keep_array => Operand::Code(c.node(t)?),
        _ => match c.operand(t)? {
            Operand::Code(_) => return Ok(None),
            o => o,
        },
    };
    let gen = CallCode::build(c, plan)?;
    let (v, f, hops, slot) = (c.pool.func(f), *f, *hops, *slot);
    Ok(Some(code(move |ctx, input, fr| {
        if !ctx.stack_low_now() {
            if let Value::Function(FuncData::Native(n)) = super::builtin_value(v, f, hops, slot, fr) {
                if std::ptr::eq(*n, f) {
                    if let Value::String(s) = a0.get(ctx, input, fr)? {
                        match a1.get(ctx, input, fr)? {
                            Value::String(t) => return Ok(Value::Bool(s.as_str().contains(t.as_str()))),
                            Value::Regex(re) => {
                                if let Ok(m) = crate::runtime::builtins::string::regex::regex_exec(re, s.as_str(), 0) {
                                    return Ok(Value::Bool(m.is_some()));
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        gen.run(ctx, input, fr, None)
    })))
}

pub fn apply_code(c: &Compiler, lhs: &ir::Node, rhs: &ir::Node, pos: usize) -> Result<Code> {
    let l = c.node(lhs)?;
    // `x ~> f(args)` calls `f(x, args)`; a `$eval` value on the right (lowered to a call of
    // `EVAL_REF`) is a function value, not a call
    let is_eval_ref =
        |p: &CallPlan| matches!(&p.proc.kind, ir::Kind::Builtin { f, .. } if std::ptr::eq(*f, &super::eval::EVAL_REF));
    if let ir::Kind::Call(plan) = &rhs.kind {
        if is_eval_ref(plan) {
            return apply_value_code(l, c.node(rhs)?, pos);
        }
        let cc = CallCode::build(c, plan)?;
        return Ok(code(move |ctx, input, fr| {
            let lv = l(ctx, input, fr)?;
            cc.run(ctx, input, fr, Some(lv))
        }));
    }
    apply_value_code(l, c.node(rhs)?, pos)
}

/// `lhs ~> rhs` where `rhs` evaluates to a function value: compose or apply.
fn apply_value_code(l: Code, r: Code, pos: usize) -> Result<Code> {
    Ok(code(move |ctx, input, fr| {
        let lv = l(ctx, input, fr)?;
        let func = r(ctx, input, fr)?;
        if !(func.is_function() || func.is_regex()) {
            return Err(JsonataError::with_args("T2006", pos, &[("value", json_arg(func))]).boxed());
        }
        // a regex literal is a function in jsonata (`isFunction`): compose it too
        if lv.is_function() || lv.is_regex() {
            let env = Frame::new(ctx.arena, None, 2);
            env.set(0, lv);
            env.set(1, func);
            return Ok(make_closure(ctx, &CHAIN as *const LambdaCode, 1, Value::Undefined, Some(env)));
        }
        apply(ctx, func, &[lv], Value::Null, "")
    }))
}

pub fn partial_code(c: &Compiler, plan: &CallPlan) -> Result<Code> {
    let mut args = Vec::new();
    for a in &plan.args {
        let is_ph = matches!(a.kind, ir::Kind::Placeholder);
        args.push((c.node(a)?, is_ph));
    }
    let proc = c.node(&plan.proc)?;
    let hint = match &plan.hint {
        Some(h) => Some(c.node(h)?),
        None => None,
    };
    let (name, pos) = (plan.name.clone(), plan.pos);
    Ok(code(move |ctx, input, fr| {
        let mut bound: Vec<Value> = Vec::with_capacity(args.len());
        for (a, ph) in &args {
            if *ph {
                bound.push(crate::runtime::lambda::hole());
            } else {
                bound.push(a(ctx, input, fr)?);
            }
        }
        let p = proc(ctx, input, fr)?;
        if p.is_undefined() {
            if let Some(h) = &hint {
                if !h(ctx, input, fr)?.is_undefined() {
                    return Err(JsonataError::with_args("T1007", pos, &[("token", Arg::Str(name.clone()))]).boxed());
                }
            }
        }
        if !p.is_function() {
            return Err(JsonataError::with_args("T1008", pos, &[("token", Arg::Str(name.clone()))]).boxed());
        }
        let slice = ctx.arena.alloc_slice(&bound);
        Ok(Value::Function(ctx.arena.bump().alloc(FuncData::Partial { target: p, args: slice })))
    }))
}

pub fn lambda_code(c: &Compiler, l: &Arc<LambdaPlan>) -> Result<Code> {
    let sig = match &l.signature {
        Some(s) => Some(Signature::parse(s)?),
        None => None,
    };
    let body = c.node(&l.body)?;
    let reuse_frame = c.fast && !crate::ir::may_capture_frame(&l.body);
    // the direct comparator check skips the lambda body and so its depth / time / arena guards
    let cmp =
        if c.fast && !c.limits.any() && l.params == 2 && l.signature.is_none() { cmp_spec(c, &l.body) } else { None };
    let lc = Arc::new(LambdaCode::User { nparams: l.params, frame_slots: l.frame_slots, body, sig, reuse_frame, cmp });
    let arity = l.params as u16;
    Ok(code(move |ctx, input, fr| Ok(make_closure(ctx, Arc::as_ptr(&lc), arity, input, Some(fr)))))
}

pub fn thunk_code(c: &Compiler, t: &ThunkPlan) -> Result<Code> {
    let proc = c.node(&t.proc)?;
    let mut args = Vec::new();
    for a in &t.args {
        args.push(c.node(a)?);
    }
    // A tail call of a built-in needs no trampoline: when the built-in is not shadowed and its
    // arguments satisfy its signature without a context item (as they are, or padded with
    // undefined), run it right here instead of allocating a thunk. Otherwise the thunk is built from
    // the values already evaluated (never evaluating the arguments twice); the trampoline then
    // validates them against the outer call site's context, as before.
    let known = match &t.proc.kind {
        ir::Kind::Builtin { f, .. } if c.fast && t.args.len() <= 8 => Some((*f, native_sig(f))),
        _ => None,
    };
    let known_builtin = known.is_some_and(|(f, _)| is_builtin_fn(f));

    let (name, pos) = (t.name.clone(), t.pos);
    let lc = Arc::new(LambdaCode::Thunk { proc, args, name: name.clone(), pos });
    let ready = Arc::new(LambdaCode::Ready { name: name.clone(), pos });
    Ok(code(move |ctx, input, fr| {
        let LambdaCode::Thunk { proc, args, .. } = &*lc else { unreachable!("thunk code") };
        let p = proc(ctx, input, fr)?;
        if args.len() > 8 {
            let mut ev = Vec::with_capacity(args.len());
            for a in args {
                ev.push(a(ctx, input, fr)?);
            }
            return Ok(pend_tail(ctx, &lc, p, &ev));
        }
        let mut buf = [Value::Undefined; 8];
        for (i, a) in args.iter().enumerate() {
            buf[i] = a(ctx, input, fr)?;
        }
        let argv = &buf[..args.len()];
        if let (Some((kn, ksig)), Value::Function(FuncData::Native(n))) = (&known, p) {
            if std::ptr::eq(*kn, *n) {
                match ksig {
                    None => return call_known(known_builtin, ctx, n, argv).map_err(|e| fix_err(e, pos, &name)),
                    Some(s) if s.accepts_as_is(ctx, argv) => {
                        return call_known(known_builtin, ctx, n, argv).map_err(|e| fix_err(e, pos, &name))
                    }
                    Some(s) if s.accepts_padded(ctx, argv).is_some() => {
                        let mut padded = [Value::Undefined; 8];
                        padded[..argv.len()].copy_from_slice(argv);
                        return call_known(known_builtin, ctx, n, &padded[..s.param_count()])
                            .map_err(|e| fix_err(e, pos, &name));
                    }
                    Some(_) => {
                        let env = Frame::new(ctx.arena, None, argv.len() + 1);
                        env.set(0, p);
                        for (i, a) in argv.iter().enumerate() {
                            env.set(i + 1, *a);
                        }
                        return Ok(make_closure(ctx, Arc::as_ptr(&ready), 0, input, Some(env)));
                    }
                }
            }
        }
        Ok(pend_tail(ctx, &lc, p, argv))
    }))
}

// ---------------------------------------------------------------------------------------------
// transform
// ---------------------------------------------------------------------------------------------

pub fn transform_code(c: &Compiler, t: &TransformPlan) -> Result<Code> {
    let tc = TransformCode {
        pattern: c.node(&t.pattern)?,
        update: c.node(&t.update)?,
        delete: match &t.delete {
            Some(d) => Some(c.node(d)?),
            None => None,
        },
        clone_loc: t.clone_loc.clone(),
        clone_builtin: t.clone_builtin.map(|f| c.pool.func(f)),
        update_pos: t.update.pos,
        delete_pos: t.delete.as_ref().map(|d| d.pos).unwrap_or(0),
        pos: t.pos,
        sig: Signature::parse("<(oa):o>")?,
    };
    let lc = Arc::new(LambdaCode::Transform(Box::new(tc)));
    Ok(code(move |ctx, input, fr| Ok(make_closure(ctx, Arc::as_ptr(&lc), 1, input, Some(fr)))))
}

fn obj_ptr(v: Value<'_>) -> Option<usize> {
    match v {
        Value::Object(o) => Some(o as *const _ as usize),
        _ => None,
    }
}

fn run_transform<'a>(ctx: &mut Ctx<'a>, t: &TransformCode, cl: &Closure, arg: Value<'a>) -> Result<Value<'a>> {
    if arg.is_undefined() {
        return Ok(Value::Undefined);
    }
    let arena = ctx.arena;
    let env = cl.env().expect("transform frame");
    // `$clone` as seen from the transform's definition site
    let clone_fn = match &t.clone_loc {
        Loc::Slot { hops, slot } => env.up(*hops).get(*slot as usize),
        Loc::Dyn(n) => env.lookup(n).unwrap_or(Value::Undefined),
        Loc::Unbound => Value::Undefined,
    };
    let clone_fn = if clone_fn.is_undefined() { t.clone_builtin.unwrap_or(Value::Undefined) } else { clone_fn };
    if !clone_fn.is_function() {
        return Err(JsonataError::with_args("T2013", t.pos, &[]).boxed());
    }
    let result = apply(ctx, clone_fn, &[arg], Value::Null, "clone")?;
    let matches = (t.pattern)(ctx, result, env)?;
    if matches.is_undefined() {
        return Ok(result);
    }
    let list: Vec<Value<'a>> = if matches.is_array() { matches.array_iter(arena).collect() } else { vec![matches] };
    let mut edits: Edits<'a> = Edits::default();
    for m in list {
        let key = match obj_ptr(m) {
            Some(k) => k,
            None => {
                // non-objects cannot be updated; still evaluate for errors
                let u = (t.update)(ctx, m, env)?;
                if !u.is_undefined() && (!u.is_object()) {
                    return Err(JsonataError::with_args("T2011", t.update_pos, &[("value", json_arg(u))]).boxed());
                }
                // the delete clause is still evaluated and validated (jsonata: T2012)
                if let Some(dc) = &t.delete {
                    let del = dc(ctx, m, env)?;
                    if !del.is_undefined() {
                        let ok =
                            if del.is_array() { del.array_iter(arena).all(|v| v.is_string()) } else { del.is_string() };
                        if !ok {
                            return Err(
                                JsonataError::with_args("T2012", t.delete_pos, &[("value", json_arg(del))]).boxed()
                            );
                        }
                    }
                }
                continue;
            }
        };
        let mut cur = edits.get(&key).copied().unwrap_or(m);
        let update = (t.update)(ctx, cur, env)?;
        if !update.is_undefined() {
            if !update.is_object() {
                return Err(JsonataError::with_args("T2011", t.update_pos, &[("value", json_arg(update))]).boxed());
            }
            cur = match arena.object_merge(ctx.engine, cur, update) {
                Some(m) => m,
                None => {
                    let mut pairs: Vec<(&str, Value<'a>)> = cur.object_iter(arena).collect();
                    pairs.extend(update.object_iter(arena));
                    arena.object_from_pairs(ctx.engine, &pairs)
                }
            };
            edits.insert(key, cur);
        }
        if let Some(dc) = &t.delete {
            let del = dc(ctx, cur, env)?;
            if !del.is_undefined() {
                let items: Vec<Value<'a>> = if del.is_array() { del.array_iter(arena).collect() } else { vec![del] };
                if !items.iter().all(|v| v.is_string()) {
                    return Err(JsonataError::with_args("T2012", t.delete_pos, &[("value", json_arg(del))]).boxed());
                }
                let names: Vec<&str> = items.iter().filter_map(|v| v.as_str()).collect();
                let pairs: Vec<(&str, Value<'a>)> =
                    cur.object_iter(arena).filter(|(k, _)| !names.contains(k)).collect();
                cur = arena.object_from_pairs(ctx.engine, &pairs);
                edits.insert(key, cur);
            }
        }
    }
    if edits.is_empty() {
        return Ok(result);
    }
    Ok(rebuild(ctx, result, &edits))
}

type Edits<'a> = HashMap<usize, Value<'a>, crate::runtime::shape::FxBuild>;

fn rebuild<'a>(ctx: &Ctx<'a>, v: Value<'a>, edits: &Edits<'a>) -> Value<'a> {
    let arena = ctx.arena;
    if matches!(v, Value::Object(_) | Value::Array(_)) && crate::runtime::budget::stop() {
        return v;
    }
    match v {
        Value::Object(_) => {
            let base = obj_ptr(v).and_then(|k| edits.get(&k).copied()).unwrap_or(v);
            if let Value::Object(o) = base {
                if o.dict.is_none() {
                    // unchanged children: return the object itself; else same keys, new values
                    let mut changed = false;
                    let mut vals = arena.vec_with_capacity(o.values.len());
                    for c in o.values {
                        let r = rebuild(ctx, *c, edits);
                        changed |= !same_value(r, *c);
                        vals.push(r);
                    }
                    if !changed {
                        return base;
                    }
                    if let Some(r) = arena.object_like(base, &vals) {
                        return r;
                    }
                }
            }
            let pairs: Vec<(&str, Value<'a>)> =
                base.object_iter(arena).map(|(k, c)| (k, rebuild(ctx, c, edits))).collect();
            arena.object_from_pairs(ctx.engine, &pairs)
        }
        Value::Array(a) => {
            let mut changed = false;
            let mut items = arena.vec_with_capacity(a.items.len());
            for c in a.items.iter() {
                let r = rebuild(ctx, *c, edits);
                changed |= !same_value(r, *c);
                items.push(r);
            }
            if !changed {
                return v;
            }
            arena.array(&items, a.flags)
        }
        _ => v,
    }
}

/// Identity for composites, equality for scalars (is `rebuild` returning its input unchanged?).
fn same_value(a: Value<'_>, b: Value<'_>) -> bool {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => std::ptr::eq(x, y),
        (Value::Array(x), Value::Array(y)) => std::ptr::eq(x, y),
        (Value::Object(_), _) | (Value::Array(_), _) | (_, Value::Object(_)) | (_, Value::Array(_)) => false,
        (Value::String(x), Value::String(y)) => std::ptr::eq(x.as_str().as_ptr(), y.as_str().as_ptr()),
        (Value::Number(x), Value::Number(y)) => x.to_bits() == y.to_bits(),
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Null, Value::Null) | (Value::Undefined, Value::Undefined) => true,
        _ => false,
    }
}

// ---------------------------------------------------------------------------------------------
// comparator lambdas
// ---------------------------------------------------------------------------------------------

/// One side of a comparator: parameter 0 or 1, optionally one plain field of it.
struct CmpSide {
    param: u8,
    field: Option<(Box<str>, crate::runtime::shape::Symbol, crate::runtime::shape::FieldCache)>,
}

/// `function($l, $r){ $l.f > $r.g }` and friends, compiled to a direct check.
pub struct CmpSpec {
    op: crate::ast::BinaryOp,
    l: CmpSide,
    r: CmpSide,
}

fn cmp_side(c: &Compiler, n: &ir::Node) -> Option<CmpSide> {
    if !n.preds.is_empty() || n.group.is_some() || n.keep_array {
        return None;
    }
    if let ir::Kind::Var(Loc::Slot { hops: 0, slot }) = &n.kind {
        return (*slot < 2).then_some(CmpSide { param: *slot as u8, field: None });
    }
    let (hops, slot, name) = super::fuse::var_field_parts(n)?;
    (hops == 0 && slot < 2).then(|| CmpSide {
        param: slot as u8,
        field: Some((name.into(), c.engine.intern(name), crate::runtime::shape::FieldCache::new())),
    })
}

fn cmp_spec(c: &Compiler, body: &ir::Node) -> Option<CmpSpec> {
    use crate::ast::BinaryOp::{Ge, Gt, Le, Lt};
    if !body.preds.is_empty() || body.group.is_some() || body.keep_array {
        return None;
    }
    let ir::Kind::Binary { op, lhs, rhs } = &body.kind else { return None };
    if !matches!(op, Lt | Le | Gt | Ge) {
        return None;
    }
    Some(CmpSpec { op: *op, l: cmp_side(c, lhs)?, r: cmp_side(c, rhs)? })
}

fn cmp_operand<'a>(
    side: &CmpSide,
    a: Value<'a>,
    b: Value<'a>,
    arena: &'a crate::runtime::arena::Arena,
) -> Option<Value<'a>> {
    let v = if side.param == 0 { a } else { b };
    match &side.field {
        None => Some(v),
        Some((name, sym, cache)) => {
            if !v.is_object() {
                return None;
            }
            Some(v.object_get_cached(cache, *sym, name, arena))
        }
    }
}

/// The result of `spec` for `(a, b)` when both operands are numbers or both strings; `None` otherwise
/// (then the lambda runs and produces the value or the error).
fn cmp_eval<'x>(data: *const (), arena: &'x crate::runtime::arena::Arena, a: Value<'x>, b: Value<'x>) -> Option<bool> {
    use crate::ast::BinaryOp::{Gt, Le, Lt};
    // SAFETY: `data` is the address of a `CmpSpec` inside the `LambdaCode` of the running expression
    // (see `cmp_hook`), which outlives the evaluation.
    let spec = unsafe { &*(data as *const CmpSpec) };
    let (x, y) = (cmp_operand(&spec.l, a, b, arena)?, cmp_operand(&spec.r, a, b, arena)?);
    match (x, y) {
        (Value::Number(p), Value::Number(q)) => Some(match spec.op {
            Lt => p < q,
            Le => p <= q,
            Gt => p > q,
            _ => p >= q,
        }),
        (Value::String(p), Value::String(q)) => {
            let o = crate::runtime::path::cmp_str(p.as_str(), q.as_str());
            Some(match spec.op {
                Lt => o == std::cmp::Ordering::Less,
                Le => o != std::cmp::Ordering::Greater,
                Gt => o == std::cmp::Ordering::Greater,
                _ => o != std::cmp::Ordering::Less,
            })
        }
        _ => None,
    }
}

/// `Ctx::cmp_hook`: the direct check of a comparator lambda, if it has one.
pub fn cmp_hook<'a>(f: Value<'a>) -> Option<crate::runtime::ctx::FastCmp> {
    if let Value::Function(FuncData::Lambda(l)) = f {
        if let Some(cl) = l.code.downcast_ref::<Closure>() {
            if let LambdaCode::User { cmp: Some(spec), sig: None, .. } = cl.code() {
                return Some(crate::runtime::ctx::FastCmp {
                    eval: cmp_eval,
                    data: spec as *const CmpSpec as *const (),
                });
            }
        }
    }
    None
}
