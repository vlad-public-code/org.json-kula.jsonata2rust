//! Time budget for code that runs inside a single native step and walks a value without a
//! `Ctx`: deep comparison, `**`, flattening, cloning, serialisation.
//!
//! A value built at run time can share sub-values (`$c := ...; {"a": $c, "b": $c}` repeated),
//! so a walk over its *tree* can be exponentially longer than the arena it occupies. The node and
//! lambda-call guards of [`Limits`](crate::Limits) never see such a walk, so every walker calls
//! [`stop`] once per container it enters. When the evaluation has a time limit
//! (`Limits::timeout_ms`), [`stop`] reads the clock every [`CHECK_EVERY`] calls and, past the
//! deadline, records the hit and answers `true`; the walker then returns a neutral value (or an
//! error), and `Expression::evaluate*` reports `D1012` for the whole evaluation, so a cut-short
//! result is never observable (the same protocol as [`stack::trip`](crate::runtime::stack)).
//!
//! The state is per thread and installed by `Expression::run` only when a time limit is set; an
//! evaluation without one costs nothing here, and the countdown never reaches a clock read that
//! matters. Re-entrant evaluations (a native that evaluates another expression) save and restore
//! the enclosing state.

use std::cell::Cell;
use std::time::Instant;

/// Containers a walker enters between two clock reads.
pub(crate) const CHECK_EVERY: u32 = 4096;

struct State {
    /// countdown to the next clock read
    ticks: Cell<u32>,
    deadline: Cell<Option<Instant>>,
    /// the deadline passed during a walk
    hit: Cell<bool>,
}

thread_local! {
    static STATE: State = const {
        State { ticks: Cell::new(u32::MAX), deadline: Cell::new(None), hit: Cell::new(false) }
    };
}

/// One container visited by a walker: `true` when the evaluation is out of time (recorded).
#[inline]
pub(crate) fn tick() -> bool {
    STATE.with(|s| {
        let n = s.ticks.get();
        if n != 0 {
            s.ticks.set(n - 1);
            false
        } else {
            slow(s)
        }
    })
}

#[cold]
#[inline(never)]
fn slow(s: &State) -> bool {
    if s.hit.get() {
        return true;
    }
    match s.deadline.get() {
        Some(d) if Instant::now() > d => {
            s.hit.set(true);
            true
        }
        Some(_) => {
            s.ticks.set(CHECK_EVERY);
            false
        }
        None => {
            s.ticks.set(u32::MAX);
            false
        }
    }
}

/// For infallible walkers, once per container: `true` when the walk must stop now because the
/// native stack is exhausted or the evaluation ran out of time (both recorded).
#[inline]
pub(crate) fn stop() -> bool {
    crate::runtime::stack::trip() || tick()
}

/// The budget of an enclosing evaluation, saved by [`enter`].
pub(crate) struct Saved {
    ticks: u32,
    deadline: Option<Instant>,
    hit: bool,
}

/// Install the budget of an evaluation with this deadline; returns the enclosing one.
pub(crate) fn enter(deadline: Instant) -> Saved {
    STATE.with(|s| {
        let saved = Saved { ticks: s.ticks.get(), deadline: s.deadline.get(), hit: s.hit.get() };
        s.ticks.set(CHECK_EVERY);
        s.deadline.set(Some(deadline));
        s.hit.set(false);
        saved
    })
}

/// Remove the budget installed by [`enter`] and put `saved` back; `true` when the deadline
/// was hit by a walker in between.
pub(crate) fn leave(saved: Saved) -> bool {
    STATE.with(|s| {
        let hit = s.hit.get();
        s.ticks.set(saved.ticks);
        s.deadline.set(saved.deadline);
        s.hit.set(saved.hit);
        hit
    })
}

/// True when a walker hit the deadline of the running evaluation (used by fallible callers that
/// want to report the hit themselves).
#[inline]
pub(crate) fn was_hit() -> bool {
    STATE.with(|s| s.hit.get())
}
