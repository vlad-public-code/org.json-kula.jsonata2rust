//! Native-stack guard for recursion that follows the *shape of the data or of the expression*
//! (parser, lowering, serialisation, deep comparison, cloning, ...), as opposed to lambda calls,
//! which `Ctx` already guards.
//!
//! Two flavours:
//!
//! * `exhausted` for code that can return an error: the caller maps it to `D1011` / `S0218`.
//! * `trip` for infallible walkers (`view_eq`, `flatten_into`, ...): it records that the stack
//!   ran out and tells the walker to stop; `Expression::evaluate*` turns the record into `D1011`
//!   before returning, so the half-computed value is never observable.
//!
//! Where the platform cannot report the stack bounds (not Windows, Linux, Android, macOS,
//! FreeBSD, DragonFly or NetBSD) the first call on a thread assumes [`FALLBACK_BUDGET`] bytes
//! below the position of that first call: evaluate on threads with at least 1 MiB + [`RESERVE`]
//! of stack still *free below the point of the first evaluation* there (2 MiB, the Rust default
//! for spawned threads, is recommended everywhere), or state the real bounds with
//! [`set_thread_stack_bounds`].
//!
//! # Code running on another stack (coroutines, fibers)
//! The bounds are cached per OS thread. `low`, called once per evaluation, checks that the
//! current stack position lies inside the cached bounds and queries again when it does not (a
//! Windows fiber reports its own bounds). When the position is outside what the OS reports for
//! the thread (a stackful coroutine on a heap-allocated stack), the guard assumes
//! [`FALLBACK_BUDGET`] bytes below the current position. Code that runs evaluations on stacks
//! smaller than that should state the real bounds with [`set_thread_stack_bounds`].

use std::cell::Cell;

/// Headroom that must remain free (built-ins, formatting and the frames between two checks).
pub const RESERVE: usize = 160 * 1024;
/// Assumed usable stack when the platform cannot tell (spawned Rust threads default to 2 MiB),
/// measured from the first check on the thread, not from the real stack top.
pub const FALLBACK_BUDGET: usize = 1024 * 1024;

thread_local! {
    /// `(low, high)` of the stack this thread runs on (`usize::MAX` = not known yet). One cell,
    /// so the hot check costs a single thread-local access.
    static BOUNDS: Cell<(usize, usize)> = const { Cell::new((usize::MAX, usize::MAX)) };
    /// Bounds set by [`set_thread_stack_bounds`]: used as they are, never re-queried.
    static PINNED: Cell<bool> = const { Cell::new(false) };
    static TRIPPED: Cell<bool> = const { Cell::new(false) };
}

#[inline(never)]
fn init(here: usize) -> usize {
    let (mut low, mut high) = crate::runtime::ctx::current_stack_bounds();
    if low == 0 || here < low || here > high {
        // unknown platform, or running on a stack the OS does not report for this thread:
        // assume a fixed budget below here; a position more than that above here means the
        // code has moved to yet another stack, which triggers a new query
        low = here.saturating_sub(FALLBACK_BUDGET);
        high = here.saturating_add(FALLBACK_BUDGET);
    }
    BOUNDS.with(|c| c.set((low, high)));
    low
}

/// True when fewer than [`RESERVE`] bytes of native stack remain on this thread.
#[inline]
pub(crate) fn exhausted() -> bool {
    let marker = 0u8;
    let here = &marker as *const u8 as usize;
    let (low, high) = BOUNDS.with(|c| c.get());
    if here >= low.saturating_add(RESERVE) && here <= high {
        return false;
    }
    let low = refresh(here, low, high);
    here < low.saturating_add(RESERVE)
}

/// The cached low bound if `here` lies on the cached stack (or the bounds are pinned), else a
/// fresh query.
#[cold]
#[inline(never)]
fn refresh(here: usize, low: usize, high: usize) -> usize {
    if low != usize::MAX && ((here >= low && here <= high) || PINNED.with(|c| c.get())) {
        low
    } else {
        init(here)
    }
}

/// Lowest usable address of the stack this code runs on: the platform's answer, or
/// [`FALLBACK_BUDGET`] below the current position where the platform cannot tell. Cached per
/// thread and re-checked against the current position (see the module docs).
#[inline]
pub(crate) fn low() -> usize {
    let marker = 0u8;
    let here = &marker as *const u8 as usize;
    let (low, high) = BOUNDS.with(|c| c.get());
    if here >= low && here <= high {
        return low;
    }
    refresh(here, low, high)
}

/// Declare the bounds (`low..high` addresses) of the stack the evaluations on the current thread
/// run on, for code that runs them on a stack the OS does not know about (a stackful coroutine
/// with a small stack). `None` returns to detection. The setting is per thread.
///
/// # Safety
/// The bounds turn off detection: every native-stack guard of the evaluator trusts them. They
/// must describe the stack the calling thread runs on (its usable part, `low` being the lowest
/// address the code may touch) for as long as they are set, i.e. until the next call on this
/// thread. Bounds that are too wide let a deep expression or deeply nested data overflow the
/// stack, which corrupts memory on a stack without a guard page. Stacks used this way should
/// have a guard page.
pub unsafe fn set_thread_stack_bounds(bounds: Option<(usize, usize)>) {
    match bounds {
        Some((low, high)) => {
            debug_assert!(low < high, "stack bounds: low must be below high");
            BOUNDS.with(|c| c.set((low, high)));
            PINNED.with(|c| c.set(true));
        }
        None => {
            BOUNDS.with(|c| c.set((usize::MAX, usize::MAX)));
            PINNED.with(|c| c.set(false));
        }
    }
}

/// For infallible walkers: `true` (and remembers it) when the stack is exhausted; the walker must
/// then return a neutral value immediately.
#[inline]
pub(crate) fn trip() -> bool {
    if exhausted() {
        TRIPPED.with(|c| c.set(true));
        true
    } else {
        false
    }
}

/// Reads and clears the record; pair with [`restore`] around a nested phase (compiling an `$eval`
/// source inside an evaluation) so the outer record is not lost.
#[inline]
pub(crate) fn take() -> bool {
    TRIPPED.with(|c| c.replace(false))
}

/// Puts a record taken with [`take`] back.
#[inline]
pub(crate) fn restore(prev: bool) {
    if prev {
        TRIPPED.with(|c| c.set(true));
    }
}

/// `S0218`: the expression is nested too deeply for the native stack.
pub(crate) fn too_deep(position: usize) -> Box<crate::error::JsonataError> {
    crate::error::JsonataError::new("S0218", position, None, None).boxed()
}
