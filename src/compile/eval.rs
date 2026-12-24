//! Native function lookup, program compilation and `$eval`.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use crate::analysis::{Scope, ScopeKind, Scopes};
use crate::error::{Arg, JsonataError, Result};
use crate::ir::lower::{lower_eval, lower_program};
use crate::ir::Program;
use crate::runtime::ctx::{Ctx, Limits};
use crate::runtime::lambda::Frame;
use crate::runtime::shape::EngineInner;
use crate::runtime::value::{flags, FuncData, LambdaData, NativeFn, NativeFnPtr, Value};

use super::{Code, Compiler, Pool};

/// A compiled `$eval` expression (kept in the engine's bounded cache).
pub struct EvalEntry {
    pub code: Code,
    pub top_slots: usize,
    _pool: Arc<Pool>,
}

/// Texts longer than this are compiled per call and never cached.
pub(crate) const EVAL_CACHE_MAX_TEXT: usize = 4 << 10;
/// Most entries the engine's `$eval` cache holds.
pub(crate) const EVAL_CACHE_MAX_ENTRIES: usize = 256;
/// Most (estimated) bytes the engine's `$eval` cache holds.
pub(crate) const EVAL_CACHE_MAX_BYTES: usize = 4 << 20;
/// Deepest nesting of `$eval` calls (`D1011` beyond).
pub(crate) const MAX_EVAL_DEPTH: u32 = 256;

/// Estimated memory of the compiled code of a text (closure tree, pool, scope snapshot):
/// about 100 bytes per source byte, plus a fixed part.
fn code_cost(text_len: usize) -> usize {
    text_len.saturating_mul(100).saturating_add(4096)
}

type EvalKey = (String, u64, [u64; 6]);

/// The engine-wide cache of compiled `$eval` texts: at most [`EVAL_CACHE_MAX_ENTRIES`] entries
/// and [`EVAL_CACHE_MAX_BYTES`] estimated bytes, only texts up to [`EVAL_CACHE_MAX_TEXT`], least
/// recently used evicted first (one caller's traffic no longer clears everyone's entries).
#[derive(Default)]
pub struct EvalCache {
    /// entry, estimated bytes, last use
    map: HashMap<EvalKey, (Arc<EvalEntry>, usize, u64)>,
    bytes: usize,
    clock: u64,
}

impl EvalCache {
    fn get(&mut self, key: &EvalKey) -> Option<Arc<EvalEntry>> {
        self.clock += 1;
        let now = self.clock;
        self.map.get_mut(key).map(|(e, _, used)| {
            *used = now;
            e.clone()
        })
    }

    fn insert(&mut self, key: EvalKey, e: Arc<EvalEntry>, cost: usize) {
        self.clock += 1;
        if let Some((_, old, _)) = self.map.insert(key, (e, cost, self.clock)) {
            self.bytes -= old;
        }
        self.bytes += cost;
        while self.map.len() > EVAL_CACHE_MAX_ENTRIES || self.bytes > EVAL_CACHE_MAX_BYTES {
            let Some(k) = self.map.iter().min_by_key(|(_, (_, _, used))| *used).map(|(k, _)| k.clone()) else {
                break;
            };
            if let Some((_, c, _)) = self.map.remove(&k) {
                self.bytes -= c;
            }
        }
    }

    /// Number of cached entries.
    #[allow(dead_code)]
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }
}

pub static EVAL: NativeFn = NativeFn { name: "eval", min_args: 1, max_args: 2, call: fn_eval };

/// Internal: a `$eval` reference used as a *value* (`$map(xs, $eval)`, `$e := $eval`, `~> $eval`,
/// `$eval(?, ctx)`) is lowered to a call of this native at an `$eval` call site (so the call site's
/// scope, frame and context item are in `ctx`). It returns `$eval` bound to them; any other value
/// (a caller binding that shadows `$eval`) is returned unchanged. The name is not a built-in name,
/// so the call has no signature check.
pub static EVAL_REF: NativeFn = NativeFn { name: "eval#ref", min_args: 1, max_args: 1, call: eval_ref };

/// The call-site state an `$eval` value was bound to (see [`EVAL_REF`]).
struct EvalBinding {
    scope: *const crate::analysis::EvalScope,
    env: *const (),
}

// SAFETY: like `call::Closure`: the pointers are only dereferenced during the evaluation that
// created the record (it lives in that evaluation's arena), and function values never cross
// threads during an evaluation (a `Scratch` is not `Sync`). `scope` points into the closure tree of
// the running `Expression` (or of an `$eval` entry kept alive by the `Scratch`).
unsafe impl Send for EvalBinding {}
// SAFETY: see the `Send` impl above.
unsafe impl Sync for EvalBinding {}

fn eval_ref<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let v = args.first().copied().unwrap_or(Value::Undefined);
    let is_eval = matches!(v, Value::Function(FuncData::Native(n)) if std::ptr::eq(*n, &EVAL));
    match (is_eval, ctx.eval_scope, ctx.eval_env) {
        (true, Some(scope), Some(env)) => {
            let b = ctx.arena.bump();
            let rec: &'a EvalBinding = b.alloc(EvalBinding {
                scope: scope as *const crate::analysis::EvalScope,
                env: env as *const Frame<'a> as *const (),
            });
            let captured: &'a [Value<'a>] = b.alloc_slice_copy(&[ctx.eval_input]);
            let fd = b.alloc(FuncData::Lambda(LambdaData { code: rec, call: bound_eval, captured, arity: 2 }));
            Ok(Value::Function(fd))
        }
        _ => Ok(v),
    }
}

/// Entry of a bound `$eval` value: validate like a direct call, then evaluate in the bound scope.
fn bound_eval<'x>(l: &LambdaData<'x>, ctx: &mut Ctx<'x>, args: &[Value<'x>]) -> Result<Value<'x>> {
    let b = l.code.downcast_ref::<EvalBinding>().expect("bound $eval record");
    let input = l.captured.first().copied().unwrap_or(Value::Undefined);
    let validated;
    let args = match super::call::native_sig(&EVAL) {
        Some(sig) => {
            validated = sig.validate_fast(ctx, args, input, "eval")?;
            &validated[..]
        }
        None => args,
    };
    let saved = (ctx.eval_input, ctx.eval_env, ctx.eval_scope);
    ctx.eval_input = input;
    // SAFETY: see `EvalBinding`: both were taken from this evaluation (`'x`).
    ctx.eval_env = Some(unsafe { &*(b.env as *const Frame<'x>) });
    // SAFETY: as above; the scope lives in the closure tree of the running expression.
    ctx.eval_scope = Some(unsafe { &*b.scope });
    let r = fn_eval(ctx, args);
    (ctx.eval_input, ctx.eval_env, ctx.eval_scope) = saved;
    r
}

static BUILTINS: OnceLock<HashMap<&'static str, &'static NativeFn>> = OnceLock::new();

/// The process-wide table of built-in functions by name (`$eval` included).
pub fn builtin_table() -> &'static HashMap<&'static str, &'static NativeFn> {
    BUILTINS.get_or_init(|| {
        let mut m: HashMap<&'static str, &'static NativeFn> = HashMap::new();
        for n in crate::runtime::builtins::all() {
            m.insert(n.name, n);
        }
        m.insert("eval", &EVAL);
        // Adaptations of built-ins to reference behaviour the native table cannot express
        // (see docs/design.md "built-in adaptations"):
        //  * `$string` has JavaScript arity 1 (its `prettify` parameter has a default), which
        //    decides how many arguments `$map`/`$filter`/... pass to it;
        //  * the URL functions report malformed input as D3140 with the quoted offending value,
        //    including the lone-surrogate marker produced by the lexer (only when an expression
        //    of the evaluation can contain one: `Ctx::lone_surrogates`).
        let mut orig: HashMap<&'static str, NativeFnPtr> = HashMap::new();
        let mut over: Vec<(&'static str, &'static NativeFn)> = Vec::new();
        for (name, call) in [
            ("encodeUrl", url_encode_uri as NativeFnPtr),
            ("encodeUrlComponent", url_encode_component),
            ("decodeUrl", url_decode_uri),
            ("decodeUrlComponent", url_decode_component),
        ] {
            if let Some(n) = m.get(name) {
                orig.insert(name, n.call);
                let w: &'static NativeFn =
                    Box::leak(Box::new(NativeFn { name: n.name, min_args: n.min_args, max_args: n.max_args, call }));
                over.push((name, w));
            }
        }
        let _ = URL_ORIG.set(orig);
        if let Some(n) = m.get("string") {
            let w: &'static NativeFn =
                Box::leak(Box::new(NativeFn { name: n.name, min_args: n.min_args, max_args: 1, call: n.call }));
            over.push(("string", w));
        }
        for (k, v) in over {
            m.insert(k, v);
        }
        m
    })
}

static URL_ORIG: OnceLock<HashMap<&'static str, NativeFnPtr>> = OnceLock::new();

fn url_call<'a>(name: &'static str, ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let orig = URL_ORIG.get().and_then(|m| m.get(name)).copied().expect("url builtin");
    let a0 = args.first().copied().unwrap_or(Value::Undefined);
    let malformed = |s: &str| -> Box<JsonataError> {
        JsonataError::with_args(
            "D3140",
            0,
            &[("functionName", Arg::Str(name.to_string())), ("value", Arg::Str(s.to_string()))],
        )
        .boxed()
    };
    if name.starts_with("encode") && ctx.lone_surrogates {
        if let Some(s) = a0.as_str() {
            if s.contains('\u{FDD0}') {
                return Err(malformed(s));
            }
        }
    }
    match orig(ctx, args) {
        Err(e) if e.code == "D3140" => Err(malformed(a0.as_str().unwrap_or(""))),
        r => r,
    }
}

fn url_encode_uri<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    url_call("encodeUrl", ctx, args)
}
fn url_encode_component<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    url_call("encodeUrlComponent", ctx, args)
}
fn url_decode_uri<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    url_call("decodeUrl", ctx, args)
}
fn url_decode_component<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    url_call("decodeUrlComponent", ctx, args)
}

/// Resolve a native by name: functions registered on the engine first, then the built-ins.
pub fn lookup_native(engine: &EngineInner, name: &str) -> Option<&'static NativeFn> {
    if let Some(f) = engine.ext.natives.read().unwrap_or_else(|e| e.into_inner()).get(name) {
        return Some(f);
    }
    builtin_table().get(name).copied()
}

/// `f` is the built-in of its name itself, not a native registered on the engine under that name
/// (`lookup_native` prefers those). Fused paths and kernels replace a call by their own code, so
/// they must check identity, never the name.
pub fn is_builtin(f: &NativeFn) -> bool {
    builtin_table().get(f.name).is_some_and(|b| std::ptr::eq(*b, f))
}

/// Lower a parsed expression only (what `Expression::explain` prints; the compiled expression
/// does not keep its IR).
pub(crate) fn lower_only(engine: &Arc<EngineInner>, ast: &crate::ast::Ast) -> Result<Program> {
    lower_program(ast, &|n: &str| lookup_native(engine, n))
}

/// Lower and compile a parsed expression.
pub fn compile_program(
    engine: &Arc<EngineInner>,
    ast: &crate::ast::Ast,
    limits: Limits,
    fast: bool,
    use_cranelift: bool,
) -> Result<(Program, Code, Arc<Pool>)> {
    let lookup = |n: &str| lookup_native(engine, n);
    let prog = lower_program(ast, &lookup)?;
    let mut c = Compiler::new(engine.clone(), limits);
    c.fast = fast;
    #[cfg(feature = "cranelift")]
    if use_cranelift && fast && !limits.any() {
        // the pool is not shared yet
        if let Some(p) = Arc::get_mut(&mut c.pool) {
            p.jit = crate::jit::Jit::new();
        }
    }
    #[cfg(not(feature = "cranelift"))]
    let _ = use_cranelift;
    let root = c.node(&prog.root)?;
    #[cfg(feature = "cranelift")]
    if let Some(j) = &c.pool.jit {
        j.finish();
    }
    Ok((prog, root, c.pool.clone()))
}

/// Everything of [`Limits`] that is compiled into (or checked by) the code of an `$eval` entry, so
/// an entry compiled under one set of limits is never reused under another; plus the generation of
/// the engine's registered natives, which name resolution depends on.
fn entry_key(l: &Limits, natives_gen: u64) -> [u64; 6] {
    [l.max_depth as u64, l.timeout_ms, l.max_sequence as u64, l.max_arena_bytes as u64, l.u1001 as u64, natives_gen]
}

/// `D3120` / `D3121` around an inner message (cut to [`crate::error::MAX_ARG_BYTES`] by
/// `with_args`).
fn eval_err(code: &str, msg: &str) -> Box<JsonataError> {
    JsonataError::with_args(code, 0, &[("value", Arg::Str(msg.to_string()))]).boxed()
}

/// An error raised by `$eval`'d code becomes `D3121`, except a `D3121` of a nested `$eval`,
/// which passes through unchanged: wrapping again at every level quoted the message once more
/// per level, so nested `$eval`s produced exponentially long messages.
fn wrap_dynamic(e: Box<JsonataError>) -> Box<JsonataError> {
    if e.code == "D3121" {
        e
    } else {
        eval_err("D3121", &e.message)
    }
}

fn fn_eval<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> Result<Value<'a>> {
    let e = args.first().copied().unwrap_or(Value::Undefined);
    if e.is_undefined() {
        return Ok(Value::Undefined);
    }
    let text = match e.as_str() {
        Some(t) => t,
        None => return Err(eval_err("D3120", "not a string")),
    };
    let max_src = match ctx.limits.max_eval_source_bytes {
        0 => crate::runtime::ctx::MAX_EVAL_SOURCE_BYTES,
        n => n,
    };
    if text.len() > max_src {
        return Err(eval_err("D3120", &format!("the expression is longer than the maximum of {max_src} bytes")));
    }
    if ctx.eval_depth >= MAX_EVAL_DEPTH {
        return Err(JsonataError::with_args("D1011", 0, &[("value", Arg::Num(MAX_EVAL_DEPTH as f64))]).boxed());
    }
    let arena = ctx.arena;
    let mut input = ctx.eval_input;
    if let Some(f) = args.get(1) {
        if !f.is_undefined() {
            input = *f;
            if input.is_array() && !input.is_sequence() {
                input = arena.array(&[input], flags::SEQUENCE | flags::OUTER);
            }
        }
    }
    let engine = match ctx.engine_arc {
        Some(e) => e.clone(),
        None => return Err(eval_err("D3120", "no engine available for $eval")),
    };
    let (scope_id, mut parent) = match ctx.eval_scope {
        Some(s) => (s.id, ctx.eval_env),
        None => (0, None),
    };
    if crate::lexer::may_have_lone_surrogate(text) {
        ctx.lone_surrogates = true;
    }
    // acquire: pairs with the release increment in `Engine::register_function`
    let gen = engine.ext.natives_gen.load(std::sync::atomic::Ordering::Acquire);
    let cacheable = text.len() <= EVAL_CACHE_MAX_TEXT;
    let key = if cacheable { Some((text.to_string(), scope_id, entry_key(&ctx.limits, gen))) } else { None };
    let cached = match &key {
        Some(k) => engine.ext.eval_cache.lock().unwrap_or_else(|e| e.into_inner()).get(k),
        None => None,
    };
    let entry = match cached {
        Some(e) => e,
        None => {
            // the compiled code lives on the system heap until the scratch is reset: count the
            // compile's working memory against the arena limit before doing it
            ctx.check_alloc(text.len().saturating_mul(16))?;
            let ast = crate::parser::parse(text).map_err(|e| eval_err("D3120", &e.message))?;
            // as for the main expression: no optimizer under limits (it changes the node count the
            // depth limit counts), and a stack record set while optimising stays local to this
            // compilation (the tree is only left un-optimised; it must not void the evaluation)
            let ast = if ctx.limits.any() {
                ast
            } else {
                let prev = crate::runtime::stack::take();
                let ast = crate::optimizer::optimize(ast);
                let tripped = crate::runtime::stack::take();
                crate::runtime::stack::restore(prev);
                if tripped {
                    return Err(eval_err("D3120", "expression nested too deeply"));
                }
                ast
            };
            let base = match ctx.eval_scope {
                Some(s) => s.scopes.clone(),
                None => {
                    let mut sc = Scope::new(ScopeKind::Global);
                    sc.declare("$");
                    let mut ss = Scopes::new();
                    ss.push(sc);
                    ss
                }
            };
            let lookup = |n: &str| lookup_native(&engine, n);
            let prog = lower_eval(&ast, &lookup, base).map_err(|e| eval_err("D3120", &e.message))?;
            let c = Compiler::new(engine.clone(), ctx.limits);
            let code = c.node(&prog.root).map_err(|e| eval_err("D3120", &e.message))?;
            let entry = Arc::new(EvalEntry { code, top_slots: prog.top_frame_slots, _pool: c.pool.clone() });
            if let Some(k) = key {
                engine.ext.eval_cache.lock().unwrap_or_else(|e| e.into_inner()).insert(
                    k,
                    entry.clone(),
                    code_cost(text.len()),
                );
            }
            entry
        }
    };
    match ctx.keepalive {
        Some(k) => {
            if k.keep(entry.clone()) {
                // a distinct compiled expression stays alive until the scratch is reset: charge it
                ctx.extra_bytes = ctx.extra_bytes.saturating_add(code_cost(text.len()));
                ctx.check_alloc(0)?;
            }
        }
        // the entry must outlive the values its code returns; no evaluation runs without a keep-alive
        None => return Err(eval_err("D3120", "no evaluation context for $eval")),
    }
    if ctx.eval_scope.is_none() {
        let g = Frame::new(arena, None, 1);
        g.set(0, input);
        parent = Some(g);
    }
    let frame = Frame::new_with_binds(arena, parent, entry.top_slots, 0);
    // SAFETY: `entry` is kept alive by `ctx.keepalive` (owned by the `Scratch`) for as long as any
    // value produced by this evaluation can be used; the borrow below is only for the call.
    let code: &Code = unsafe { super::extend(&entry.code) };
    ctx.eval_depth += 1;
    let r = code(ctx, input, frame);
    ctx.eval_depth -= 1;
    r.map_err(wrap_dynamic)
}
