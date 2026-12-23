//! Optional native code generation through Cranelift (cargo feature `cranelift`, switched on per
//! expression with `CompileOptions::with_cranelift(true)`).
//!
//! # What is generated
//! *Kernels*: small native functions for the loops the closure compiler already fuses
//! (`compile/fuse.rs`): aggregates over a chain of field names, counting filters, and the lambda
//! bodies of `$map` / `$filter` / `$reduce`. A kernel never allocates and writes nothing but the
//! buffers its caller passes (results, the lambda's parameter slots) and the inline caches of its
//! own field reads. It either computes the answer or reports *deopt* (status 1) when it meets
//! anything outside the plain case (a foreign `serde_json` node, an array-valued field in the wrong
//! place, a non-finite number, ...). On deopt the caller runs the existing Rust code for the same
//! site, so results and error codes are the closure path's, byte for byte.
//!
//! # Hosts
//! x86-64 and AArch64 (little-endian) on Linux, Windows and macOS; [`layout::probe`] keeps the JIT
//! off anywhere else. Where the OS refuses executable memory (hardened runtimes without the JIT
//! entitlement, `deny_execmem`) the first failure disables the JIT of that expression, which then
//! runs on closures; `Expression::explain` reports the reason. A panic inside Cranelift is caught
//! the same way.
//!
//! # One code image per expression
//! Kernels are only *defined* while the expression compiles ([`Jit::define`]); [`Jit::finish`],
//! at the end of `compile_program`, finalizes all of them at once (one relocation pass, one
//! W^X switch of the code pages to read+execute, one instruction-cache flush) and then fills
//! every kernel's late-bound [`Entry`]. Small kernels share pages instead of taking at least
//! one each. A kernel whose entry is not bound (finalization
//! failed, or it runs before `finish`) reports deopt without calling anything, so the closure
//! path runs, exactly as for a site that got no kernel.
//!
//! # Unsafe
//! Generated code reads `Value`, `ArrayData`, `ObjectData` and `Shape` through the offsets in
//! [`layout`], which [`layout::probe`] checks against real instances before the first kernel is
//! built. The code memory is owned by [`Jit`], which lives in the compile `Pool` and is freed with
//! the `Expression`; kernels are only called from closures owned by the same `Expression`. An
//! entry point is published (with release ordering) only after `finalize_definitions` has made
//! the code executable, and read with acquire ordering. The module is crate-private: those
//! ownership rules and the buffer sizes are enforced by the callers in `compile/fuse.rs`, not by
//! the types.

pub mod chain;
pub mod expr;
pub mod hof;
pub mod layout;

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use cranelift_codegen::isa::OwnedTargetIsa;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_codegen::Context;
use cranelift_frontend::FunctionBuilderContext;
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::FuncId;

use crate::runtime::shape::{FieldCache, Symbol};
use crate::runtime::value::{ObjectData, Value};

pub use chain::{AggKind, ChainKernel};
pub use expr::{FilterKernel, MAX_VARS};
pub use hof::{HofKernel, HofKind};

/// Diagnostics for failed code generation (set `J2R_JIT_DEBUG=1`); a failure only means the site keeps its closure.
pub(crate) fn debug(args: std::fmt::Arguments<'_>) {
    if std::env::var_os("J2R_JIT_DEBUG").is_some() {
        eprintln!("jit: {args}");
    }
}

/// Lock that survives a poisoned mutex (every critical section here leaves consistent state or
/// is caught by `Jit::with`).
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The host ISA, detected once per process (`None`: unsupported host or failed layout probe).
fn host_isa() -> Option<&'static OwnedTargetIsa> {
    static ISA: OnceLock<Option<OwnedTargetIsa>> = OnceLock::new();
    ISA.get_or_init(|| {
        if !layout::probe() {
            return None;
        }
        let mut flags = settings::builder();
        flags.set("opt_level", "speed").ok()?;
        flags.set("is_pic", "false").ok()?;
        cranelift_native::builder().ok()?.finish(settings::Flags::new(flags)).ok()
    })
    .as_ref()
}

/// Most kernels one expression builds: each costs compile time and executable
/// memory, so an expression with thousands of eligible sites keeps the first ones native and runs
/// the rest as closures.
pub(crate) const MAX_JIT_SITES: usize = 64;

/// Late-bound entry point of a kernel: null until [`Jit::finish`] has finalized the expression's
/// code, then the address of the kernel's machine code (set once, never changed or cleared while
/// a kernel holds it; the code stays mapped until the owning [`Jit`] is dropped).
#[derive(Clone)]
pub(crate) struct Entry(Arc<AtomicPtr<u8>>);

impl Entry {
    fn unbound() -> Entry {
        Entry(Arc::new(AtomicPtr::new(std::ptr::null_mut())))
    }

    /// The finalized code address, or `None` while the kernel is not (or could not be) finalized;
    /// the caller then deopts. Acquire pairs with the release store in [`Jit::finish`].
    #[inline(always)]
    pub(crate) fn get(&self) -> Option<*const u8> {
        let p = self.0.load(Ordering::Acquire);
        if p.is_null() {
            None
        } else {
            Some(p as *const u8)
        }
    }
}

/// Compiler state; `JITModule` holds raw pointers and is not `Send`, but it is only touched while
/// holding the mutex (compile time) and is immutable afterwards.
struct Inner {
    /// Created with the first kernel, so expressions without an eligible site cost nothing.
    module: Option<JITModule>,
    /// Code-generation contexts: created with the first kernel and dropped by [`Jit::finish`]
    /// once the expression is compiled (their buffers keep their capacity after `clear`, about
    /// 100+ KiB, and are never used again).
    ctx: Option<Context>,
    fctx: Option<FunctionBuilderContext>,
    next_id: usize,
    /// Kernels defined since the last finalization, bound by [`Jit::finish`].
    pending: Vec<(FuncId, Entry)>,
    /// Number of `finalize_definitions` calls (one per expression with kernels; read by tests).
    #[cfg_attr(not(test), allow(dead_code))]
    finalized: usize,
    /// Code generation panicked: the module may hold a half-registered function, so it is never
    /// finalized again and the pending kernels stay unbound (they deopt).
    poisoned: bool,
}

pub struct Jit {
    inner: Mutex<Inner>,
    /// Human-readable list of the sites that got native code (for `Expression::explain`).
    sites: Mutex<Vec<String>>,
    /// Set when code generation failed for a reason that would repeat for every site (no
    /// executable memory, a panic inside Cranelift): no further kernel is attempted.
    disabled: Mutex<Option<String>>,
}

// SAFETY: see `Inner`.
unsafe impl Send for Jit {}
// SAFETY: see `Inner`.
unsafe impl Sync for Jit {}

impl Jit {
    /// A JIT for the host CPU, or `None` when the host is unsupported or the layout probe fails.
    pub fn new() -> Option<Jit> {
        host_isa()?;
        Some(Jit {
            inner: Mutex::new(Inner {
                module: None,
                ctx: None,
                fctx: None,
                next_id: 0,
                pending: Vec::new(),
                finalized: 0,
                poisoned: false,
            }),
            sites: Mutex::new(Vec::new()),
            disabled: Mutex::new(None),
        })
    }

    pub(crate) fn note(&self, s: String) {
        lock(&self.sites).push(s);
    }

    /// Descriptions of the compiled sites.
    pub fn sites(&self) -> Vec<String> {
        lock(&self.sites).clone()
    }

    /// Why code generation was switched off for this expression, if it was.
    pub fn disabled_reason(&self) -> Option<String> {
        lock(&self.disabled).clone()
    }

    /// The expression is compiled: finalize every kernel defined since the last call in one go
    /// (one set of code pages switched to read+execute, one instruction-cache flush), bind their
    /// entry points, and release the code-generation contexts. If finalizing fails (no executable
    /// memory under a W^X policy, ...) or panics, the JIT of this expression is disabled and the
    /// kernels stay unbound, so every one of them deopts to the closure path.
    pub(crate) fn finish(&self) {
        let mut g = lock(&self.inner);
        let Inner { module, ctx, fctx, pending, finalized, poisoned, .. } = &mut *g;
        *ctx = None;
        *fctx = None;
        let mut failure = None;
        if let (Some(m), false, false) = (module.as_mut(), pending.is_empty(), *poisoned) {
            let r = catch_unwind(AssertUnwindSafe(|| {
                m.finalize_definitions()
                    .map(|()| pending.iter().map(|(fid, _)| m.get_finalized_function(*fid)).collect::<Vec<_>>())
            }));
            match r {
                Ok(Ok(ptrs)) => {
                    *finalized += 1;
                    debug(format_args!("finalized {} kernels at {:?}", ptrs.len(), ptrs));
                    for ((_, entry), p) in pending.iter().zip(ptrs) {
                        // the code is executable (and the icache flushed) before it is published
                        entry.0.store(p as *mut u8, Ordering::Release);
                    }
                }
                // no executable memory (W^X policy, ...): every further kernel would fail the same way
                Ok(Err(e)) => failure = Some(format!("finalizing code failed: {e:?}")),
                Err(p) => failure = Some(format!("finalizing code panicked: {}", panic_message(&*p))),
            }
        }
        pending.clear();
        pending.shrink_to_fit();
        drop(g);
        if let Some(why) = failure {
            self.disable(why);
        }
        lock(&self.sites).shrink_to_fit();
    }

    /// How many times this expression's code was finalized (1 once it has kernels).
    #[cfg(test)]
    pub(crate) fn finalize_count(&self) -> usize {
        lock(&self.inner).finalized
    }

    /// Stop generating code for this expression (kernels already built stay valid).
    pub(crate) fn disable(&self, why: String) {
        debug(format_args!("disabled: {why}"));
        lock(&self.disabled).get_or_insert(why);
    }
}

impl Drop for Jit {
    fn drop(&mut self) {
        let g = self.inner.get_mut().unwrap_or_else(|e| e.into_inner());
        if let Some(m) = g.module.take() {
            // SAFETY: the `Expression` that owns this `Jit` is being dropped, so no kernel can run any more.
            unsafe { m.free_memory() };
        }
    }
}

/// A field read that missed the inline cache: the same lookup `Value::object_get_cached` does.
/// Owns its cache; generated code embeds the (stable, boxed) addresses of the struct and of the
/// cache word (`FieldCache::word_ptr`), never a field offset.
pub struct FieldSlow {
    pub cache: FieldCache,
    pub sym: Symbol,
    pub name: Box<str>,
}

impl FieldSlow {
    pub fn new(sym: Symbol, name: &str) -> Box<FieldSlow> {
        Box::new(FieldSlow { cache: FieldCache::new(), sym, name: name.into() })
    }
}

/// Slow path of a field read, called from generated code: writes the field's value into `out`.
/// `obj` is the `ObjectData` of a native object (generated code checks the tag first).
pub(crate) extern "C" fn field_slow(obj: *const ObjectData<'static>, fs: *const FieldSlow, out: *mut Value<'static>) {
    // SAFETY: `obj` comes from a `Value::Object` payload and `fs` from the kernel that owns it.
    unsafe {
        let o = &*obj;
        let fs = &*fs;
        // the inline read in generated code relies on this (see `layout`)
        debug_assert_eq!(o.dict.is_some(), o.shape.is_dict(), "dictionary objects carry the dictionary shape");
        let v = if o.dict.is_some() {
            o.get_name(&fs.name).unwrap_or(Value::Undefined)
        } else {
            match o.shape.lookup(fs.sym) {
                Some(slot) => {
                    fs.cache.set(o.shape.id(), slot);
                    // never panic here: unwinding out of an `extern "C"` function aborts
                    o.values.get(slot).copied().unwrap_or(Value::Undefined)
                }
                None => Value::Undefined,
            }
        };
        *out = v;
    }
}

impl Jit {
    /// Run `f` with exclusive access to the module and the codegen contexts. `None` when the JIT
    /// is disabled or `f` panicked (then it is disabled: the contexts may be half-built).
    pub(crate) fn with<R>(
        &self,
        f: impl FnOnce(&mut JITModule, &mut Context, &mut FunctionBuilderContext, usize) -> R,
    ) -> Option<R> {
        if lock(&self.disabled).is_some() {
            return None;
        }
        let mut g = lock(&self.inner);
        let Inner { module, ctx, fctx, next_id, poisoned, .. } = &mut *g;
        if *next_id >= MAX_JIT_SITES {
            drop(g);
            self.disable(format!("more than {MAX_JIT_SITES} kernel sites"));
            return None;
        }
        let id = *next_id;
        *next_id += 1;
        let r = catch_unwind(AssertUnwindSafe(|| {
            let m = match module {
                Some(m) => m,
                None => {
                    let isa = host_isa()?.clone();
                    module.insert(JITModule::new(JITBuilder::with_isa(isa, cranelift_module::default_libcall_names())))
                }
            };
            let ctx = ctx.get_or_insert_with(Context::new);
            let fctx = fctx.get_or_insert_with(FunctionBuilderContext::new);
            Some(f(m, ctx, fctx, id))
        }));
        match r {
            Ok(r) => r,
            Err(p) => {
                let msg = panic_message(&*p);
                *ctx = None;
                *fctx = None;
                *poisoned = true;
                drop(g);
                self.disable(format!("code generation panicked: {msg}"));
                None
            }
        }
    }

    /// Define one kernel: `f` declares and defines a function in the module (it must not
    /// finalize) and returns its id. The kernel is bound by [`Jit::finish`]; until then its
    /// [`Entry`] is unbound.
    pub(crate) fn define(
        &self,
        f: impl FnOnce(&mut JITModule, &mut Context, &mut FunctionBuilderContext, usize) -> Option<FuncId>,
    ) -> Option<Entry> {
        let fid = self.with(f)??;
        let entry = Entry::unbound();
        lock(&self.inner).pending.push((fid, entry.clone()));
        Some(entry)
    }
}

fn panic_message(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_in_code_generation_disables_the_jit_without_poisoning() {
        let jit = Jit::new().expect("JIT on this host");
        assert_eq!(jit.with(|_, _, _, id| id), Some(0));
        let r: Option<()> = jit.with(|_, _, _, _| panic!("boom"));
        assert!(r.is_none());
        assert!(jit.disabled_reason().unwrap().contains("boom"));
        // no further code generation, and the locks still work
        assert_eq!(jit.with(|_, _, _, id| id), None);
        jit.note("x".into());
        assert_eq!(jit.sites(), vec!["x".to_string()]);
        // a module that saw a panic is never finalized: whatever was pending stays unbound
        jit.finish();
        assert_eq!(jit.finalize_count(), 0);
        drop(jit);
    }

    /// Every kernel of an expression lives in one code image, finalized once, and all
    /// of them are bound (they run natively: the result is the closure path's).
    #[test]
    fn all_kernels_of_an_expression_are_finalized_once() {
        let engine = crate::Engine::new();
        let opts = crate::CompileOptions::default().with_cranelift(true);
        let src = r#"{"a": $sum(items.price), "b": $count(items[price > 50]), "c": $max(items.qty),
                      "d": $sum($map(items, function($i){ $i.price * $i.qty }))}"#;
        let e = engine.compile_with(src, opts).unwrap();
        let j = e.pool.jit.as_ref().expect("JIT on this host");
        assert!(j.sites().len() >= 4, "{:?}", j.sites());
        assert_eq!(j.finalize_count(), 1);
        assert!(j.disabled_reason().is_none());
        assert!(lock(&j.inner).pending.is_empty());
        let doc = engine.parse_json(br#"{"items":[{"price":10,"qty":2},{"price":60,"qty":5}]}"#).unwrap();
        let mut sc = crate::Scratch::new();
        let v = e.evaluate(&doc, &mut sc).unwrap().to_json_string().unwrap();
        assert_eq!(v, r#"{"a":70,"b":1,"c":5,"d":320}"#);
        // an expression without an eligible site creates no module and finalizes nothing
        let e2 = engine.compile_with("items.price", opts).unwrap();
        assert_eq!(e2.pool.jit.as_ref().unwrap().finalize_count(), 0);
    }

    #[test]
    fn an_unbound_entry_reports_deopt() {
        let e = Entry::unbound();
        assert!(e.get().is_none());
        let x = 7u8;
        e.0.store(&x as *const u8 as *mut u8, Ordering::Release);
        assert_eq!(e.get(), Some(&x as *const u8));
    }
}
