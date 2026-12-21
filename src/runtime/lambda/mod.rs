//! Evaluation frames and function-call plumbing shared by the compiler and the runtime.
//!
//! * [`Frame`]: the run-time environment. Variables are resolved to `(hops, slot)` at compile time,
//!   so a frame is just a parent link plus a slot array. Tuple frames and the global frame also
//!   carry names, used for the rare dynamic lookups (`%`, `@$x` bindings seen from nested
//!   expressions, `$eval`).
//! * [`signature`]: port of jsonata's `signature.js` (parse once, validate per call).

pub mod signature;

use std::cell::Cell;

use crate::runtime::arena::Arena;
use crate::runtime::value::{FuncData, Value};

pub use signature::Signature;

/// One activation record. Arena allocated, never freed individually.
pub struct Frame<'a> {
    pub parent: Option<&'a Frame<'a>>,
    slots: &'a [Cell<Value<'a>>],
    names: Names<'a>,
}

/// Slot names of a frame (for dynamic lookups).
#[derive(Clone, Copy)]
enum Names<'a> {
    None,
    Strs(&'a [&'a str]),
    /// names owned elsewhere for the frame's lifetime (the global frame borrows the
    /// expression's list instead of copying it into the arena each evaluation)
    Owned(&'a [Box<str>]),
}

impl<'a> Frame<'a> {
    /// New frame with `n` unbound (`Undefined`) slots.
    #[inline]
    pub fn new(arena: &'a Arena, parent: Option<&'a Frame<'a>>, n: usize) -> &'a Frame<'a> {
        let slots = arena.bump().alloc_slice_fill_with(n, |_| Cell::new(Value::Undefined));
        arena.bump().alloc(Frame { parent, slots, names: Names::None })
    }

    /// New frame whose slots `from..n` start as [`unbound`] (slots for `:=` bindings).
    pub fn new_with_binds(arena: &'a Arena, parent: Option<&'a Frame<'a>>, n: usize, from: usize) -> &'a Frame<'a> {
        let slots =
            arena.bump().alloc_slice_fill_with(n, |i| Cell::new(if i >= from { unbound() } else { Value::Undefined }));
        arena.bump().alloc(Frame { parent, slots, names: Names::None })
    }

    /// New frame whose slots have names (dynamic lookup by name is possible).
    pub fn with_names(arena: &'a Arena, parent: Option<&'a Frame<'a>>, names: &'a [&'a str]) -> &'a Frame<'a> {
        let slots = arena.bump().alloc_slice_fill_with(names.len(), |_| Cell::new(Value::Undefined));
        arena.bump().alloc(Frame { parent, slots, names: Names::Strs(names) })
    }

    /// [`with_names`](Self::with_names) with names that live elsewhere (no copy into the arena).
    pub fn with_owned_names(arena: &'a Arena, parent: Option<&'a Frame<'a>>, names: &'a [Box<str>]) -> &'a Frame<'a> {
        let slots = arena.bump().alloc_slice_fill_with(names.len(), |_| Cell::new(Value::Undefined));
        arena.bump().alloc(Frame { parent, slots, names: Names::Owned(names) })
    }

    /// Put every slot back to its initial state (as [`Frame::new_with_binds`] makes them), so a
    /// finished call's frame can serve the next call.
    #[inline]
    pub fn reset_with_binds(&self, from: usize) {
        for (i, c) in self.slots.iter().enumerate() {
            c.set(if i >= from { unbound() } else { Value::Undefined });
        }
    }

    #[inline]
    pub fn get(&self, i: usize) -> Value<'a> {
        self.slots[i].get()
    }
    #[inline]
    pub fn set(&self, i: usize, v: Value<'a>) {
        self.slots[i].set(v)
    }
    pub fn len(&self) -> usize {
        self.slots.len()
    }
    #[allow(dead_code)] // kept for tests and tooling (crate-private)
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// The frame `hops` levels up (0 = self).
    #[inline]
    pub fn up(&'a self, hops: u32) -> &'a Frame<'a> {
        let mut f = self;
        for _ in 0..hops {
            f = f.parent.expect("frame chain shorter than the compile-time scope chain");
        }
        f
    }

    /// Dynamic lookup by name through named frames, innermost first. A name bound to
    /// `Undefined` is treated as unbound (the search continues outwards).
    pub fn lookup(&'a self, name: &str) -> Option<Value<'a>> {
        let mut cur = Some(self);
        while let Some(f) = cur {
            let pos = |i: usize| -> Option<Value<'a>> {
                let v = f.slots[i].get();
                (!v.is_undefined() && !is_unbound(v)).then_some(v)
            };
            match f.names {
                Names::None => {}
                Names::Strs(names) => {
                    for (i, n) in names.iter().enumerate() {
                        if *n == name {
                            if let Some(v) = pos(i) {
                                return Some(v);
                            }
                        }
                    }
                }
                Names::Owned(names) => {
                    for (i, n) in names.iter().enumerate() {
                        if &**n == name {
                            if let Some(v) = pos(i) {
                                return Some(v);
                            }
                        }
                    }
                }
            }
            cur = f.parent;
        }
        None
    }
}

const UNBOUND_BITS: u64 = 0x7ff8_5a5a_dead_0001;

/// Marker stored in the slot of a `:=` variable before it is bound (a NaN with a private
/// payload; never produced by arithmetic).
#[inline]
pub fn unbound<'a>() -> Value<'a> {
    Value::Number(f64::from_bits(UNBOUND_BITS))
}

#[inline]
pub fn is_unbound(v: Value<'_>) -> bool {
    matches!(v, Value::Number(n) if n.to_bits() == UNBOUND_BITS)
}

const HOLE_BITS: u64 = 0x7ff8_5a5a_dead_0002;

/// Marker of a `?` placeholder in the bound arguments of a partial application (a NaN with a
/// private payload, distinct from [`unbound`]; never produced by arithmetic). An argument that
/// *evaluates* to undefined is bound as `Undefined`, not as a hole (jsonata `partialApply*`).
#[inline]
pub fn hole<'a>() -> Value<'a> {
    Value::Number(f64::from_bits(HOLE_BITS))
}

#[inline]
pub fn is_hole(v: Value<'_>) -> bool {
    matches!(v, Value::Number(n) if n.to_bits() == HOLE_BITS)
}

/// Number of arguments a function value takes (jsonata `getFunctionArity`): used by higher-order
/// builtins to decide how many of `(value, index, whole)` to pass.
#[allow(dead_code)] // kept for tests and tooling (crate-private)
pub fn function_arity(f: Value<'_>) -> usize {
    match f {
        Value::Function(fd) => match fd {
            FuncData::Native(n) => {
                if n.max_args == u8::MAX {
                    n.min_args as usize
                } else {
                    n.max_args as usize
                }
            }
            FuncData::Lambda(l) => l.arity as usize,
            FuncData::Partial { args, .. } => args.iter().filter(|a| is_hole(**a)).count(),
        },
        _ => 0,
    }
}
