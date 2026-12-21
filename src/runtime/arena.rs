//! Per-evaluation bump arena and the allocation API for values (SPEC D2).
//!
//! Thin wrapper over `bumpalo::Bump`. Nothing allocated here is dropped, so only `Copy`/plain-data
//! types are placed in it (all value headers are).
//!
//! # Unsafe: the extendable tails
//! Values are immutable, so accumulating with `$append($acc, x)` or `$acc & x` in `$reduce` or
//! a recursion copies the accumulator every step, and the arena keeps every copy: O(n²) memory.
//! `Arena::append_values` and `Arena::str_append` avoid that for the most recent result
//! (one record per kind, the *tail*): the result buffer gets spare capacity, and a later append
//! whose left operand is exactly that result (same start address *and* same length: no one
//! extended this version yet) writes the new items into the spare capacity and returns a new,
//! longer header over the same buffer. This is sound because
//! * every existing view of the buffer (a `&[Value]` or `&str` of length `len`) covers only the
//!   initialised prefix `[0, len)`, which is never written again: old values keep seeing exactly
//!   what they saw (values stay immutable, sharing a prefix is invisible);
//! * the spare capacity `[len, cap)` was reserved by this arena for the tail alone and no
//!   reference to it exists: it is written only through the pointer the allocation returned
//!   (its provenance covers the whole buffer), before any reference to the new range is formed;
//! * a second extension of the *same* old version fails the length check and copies instead;
//! * the record is cleared on [`reset`](Arena::reset), so it never outlives the buffer.

use bumpalo::collections::Vec as BumpVec;
use bumpalo::Bump;
use std::alloc::Layout;
use std::cell::Cell;
use std::collections::HashMap;
use std::ptr::NonNull;

use crate::runtime::shape::{hash_str_seeded, EngineInner, KeyedBuild, Shape, Trans, MAX_SHAPE_KEYS};
use crate::runtime::value::{flags, ArrayData, DictKeys, ObjectData, StrBox, Value};

/// Bump arena. Allocation takes `&self`; [`reset`](Arena::reset) takes `&mut self`, which the
/// borrow checker only permits once every `Value` allocated from it is dead.
pub struct Arena {
    bump: Bump,
    /// extendable tail of array items (see the module docs)
    arr_tail: Cell<Option<Tail>>,
    /// extendable tail of string bytes (see the module docs)
    str_tail: Cell<Option<Tail>>,
}

/// A buffer in the arena whose first `len` elements are initialised and whose remaining
/// `cap - len` elements are reserved for extending it.
#[derive(Clone, Copy)]
struct Tail {
    ptr: NonNull<u8>,
    len: usize,
    cap: usize,
}

// SAFETY: the tails point into the chunks of `bump`, which move with the arena (`Bump` is `Send`);
// they are only dereferenced through `&self` methods of this arena, which is not `Sync`.
unsafe impl Send for Arena {}

/// Smallest spare capacity (in elements) given to a growing tail.
const TAIL_MIN: usize = 16;

impl std::fmt::Debug for Arena {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Arena").field("allocated_bytes", &self.bump.allocated_bytes()).finish()
    }
}

impl Default for Arena {
    fn default() -> Self {
        Self::new()
    }
}

impl Arena {
    /// An empty arena.
    pub fn new() -> Self {
        Arena::from_bump(Bump::new())
    }
    /// An arena whose first chunk holds `bytes` bytes.
    pub fn with_capacity(bytes: usize) -> Self {
        Arena::from_bump(Bump::with_capacity(bytes))
    }
    fn from_bump(bump: Bump) -> Self {
        Arena { bump, arr_tail: Cell::new(None), str_tail: Cell::new(None) }
    }
    /// Free everything allocated so far, keeping the largest chunk for reuse (no system
    /// allocation in steady state).
    pub fn reset(&mut self) {
        self.arr_tail.set(None);
        self.str_tail.set(None);
        self.bump.reset();
    }
    /// Total capacity currently held from the system allocator.
    pub fn allocated_bytes(&self) -> usize {
        self.bump.allocated_bytes()
    }
    /// Bytes allocated since the last [`reset`](Self::reset): the capacity held minus the free
    /// tail of the current chunk. Right after a reset (one retained chunk, empty) it is 0;
    /// unusable tails of earlier chunks count as used (small).
    #[inline]
    pub fn used_bytes(&self) -> usize {
        self.bump.allocated_bytes().saturating_sub(self.bump.chunk_capacity())
    }
    /// The underlying bump allocator (for `bumpalo::collections`).
    #[inline]
    pub fn bump(&self) -> &Bump {
        &self.bump
    }

    // ---- strings ----
    /// Copy `s` into the arena.
    #[inline]
    pub fn alloc_str<'a>(&'a self, s: &str) -> &'a str {
        self.bump.alloc_str(s)
    }
    /// A string value that owns a copy of `s`.
    #[inline]
    pub fn str<'a>(&'a self, s: &str) -> Value<'a> {
        let s = self.bump.alloc_str(s);
        Value::String(self.bump.alloc(StrBox::new(s)))
    }
    /// A string value from text already placed in the arena (or in `Document`) — only the header is allocated.
    #[inline]
    pub fn str_from_arena<'a>(&'a self, s: &'a str) -> Value<'a> {
        Value::String(self.bump.alloc(StrBox::new(s)))
    }
    /// A string value that *points at* caller-owned bytes (no copy). ASCII flag is lazy.
    #[inline]
    pub fn str_ref<'a>(&'a self, s: &'a str) -> Value<'a> {
        Value::String(self.bump.alloc(StrBox::new_lazy(s)))
    }
    /// `a` followed by `b`, as an arena string. When `a` is the most recent result of this
    /// function (its very bytes, not a copy), the text is appended in place where there is spare
    /// capacity, and grows geometrically otherwise: accumulating a string with `&` in a loop
    /// takes O(n) memory instead of O(n²) (see the module docs).
    #[inline]
    pub(crate) fn str_append<'a>(&'a self, a: &str, b: &str) -> &'a str {
        self.str_append_parts(a, &[b])
    }
    /// `a` followed by every string of `rest`, as [`str_append`](Self::str_append) does for one:
    /// one reservation for all of them.
    pub(crate) fn str_append_parts<'a>(&'a self, a: &str, rest: &[&str]) -> &'a str {
        let total = rest.iter().try_fold(a.len(), |t, p| t.checked_add(p.len())).expect("capacity overflow");
        if let Some(t) = self.str_tail.get() {
            if !a.is_empty() && std::ptr::eq(a.as_ptr(), t.ptr.as_ptr()) && a.len() == t.len {
                if total <= t.cap {
                    let mut at = t.len;
                    for p in rest {
                        // SAFETY: `[at, at + p.len()) ⊆ [t.len, total)` lies in the reserved,
                        // unreferenced spare capacity of the tail buffer (module docs); `p` cannot
                        // overlap it (no reference to it exists).
                        unsafe { std::ptr::copy_nonoverlapping(p.as_ptr(), t.ptr.as_ptr().add(at), p.len()) };
                        at += p.len();
                    }
                    self.str_tail.set(Some(Tail { len: total, ..t }));
                    // SAFETY: `[0, total)` is initialised: valid UTF-8 `a` followed by valid UTF-8 parts.
                    return unsafe { str_at(t.ptr, total) };
                }
                let cap = total.saturating_mul(2).max(TAIL_MIN * 4);
                return self.new_str_tail(a, rest, total, cap);
            }
        }
        self.new_str_tail(a, rest, total, total)
    }
    /// `s` is the string most recently built by [`str_append`](Self::str_append), in full.
    #[inline]
    pub(crate) fn is_str_tail(&self, s: &str) -> bool {
        self.str_tail
            .get()
            .is_some_and(|t| !s.is_empty() && std::ptr::eq(s.as_ptr(), t.ptr.as_ptr()) && s.len() == t.len)
    }
    /// A buffer for `cap` items of `T`, at least `total`: the geometric reservation `cap` when it
    /// fits the arena's allocation limit, else exactly `total` (callers check only
    /// `total` against `max_arena_bytes`, so the spare capacity must never be what fails). Returns
    /// the buffer and its capacity.
    fn alloc_tail_buffer<T>(&self, total: usize, cap: usize) -> (NonNull<u8>, usize) {
        if cap > total {
            if let Ok(l) = Layout::array::<T>(cap) {
                if let Ok(p) = self.bump.try_alloc_layout(l) {
                    return (p, cap);
                }
            }
        }
        (self.bump.alloc_layout(Layout::array::<T>(total).expect("capacity overflow")), total)
    }

    fn new_str_tail<'a>(&'a self, a: &str, rest: &[&str], total: usize, cap: usize) -> &'a str {
        if total == 0 {
            return "";
        }
        let (ptr, cap) = self.alloc_tail_buffer::<u8>(total, cap);
        let mut at = 0;
        for p in std::iter::once(&a).chain(rest) {
            // SAFETY: fresh allocation of `cap >= total` bytes, `total` the sum of the lengths;
            // the parts lie outside it.
            unsafe { std::ptr::copy_nonoverlapping(p.as_ptr(), ptr.as_ptr().add(at), p.len()) };
            at += p.len();
        }
        self.str_tail.set(Some(Tail { ptr, len: total, cap }));
        // SAFETY: `[0, total)` was just initialised with `a` then the parts, all valid UTF-8.
        unsafe { str_at(ptr, total) }
    }

    /// Concatenate pieces into one arena string value, sized once.
    pub fn str_concat<'a>(&'a self, parts: &[&str]) -> Value<'a> {
        let total: usize = parts.iter().map(|p| p.len()).sum();
        let mut b = bumpalo::collections::String::with_capacity_in(total, &self.bump);
        for p in parts {
            b.push_str(p);
        }
        self.str_from_arena(b.into_bump_str())
    }

    // ---- arrays ----
    /// Growable value buffer living in the arena.
    #[inline]
    pub fn vec<'a>(&'a self) -> BumpVec<'a, Value<'a>> {
        BumpVec::new_in(&self.bump)
    }
    /// A growable vector of values living in the arena, with room for `n` items.
    pub fn vec_with_capacity<'a>(&'a self, n: usize) -> BumpVec<'a, Value<'a>> {
        BumpVec::with_capacity_in(n, &self.bump)
    }
    /// Copy `items` into the arena.
    #[inline]
    pub fn alloc_slice<'a>(&'a self, items: &[Value<'a>]) -> &'a [Value<'a>] {
        self.bump.alloc_slice_copy(items)
    }
    /// Array with the given [`flags`], copying `items`.
    #[inline]
    pub fn array<'a>(&'a self, items: &[Value<'a>], flags: u8) -> Value<'a> {
        self.array_from_slice(self.bump.alloc_slice_copy(items), flags)
    }
    /// Array header over a slice that already lives long enough (no copy).
    #[inline]
    pub fn array_from_slice<'a>(&'a self, items: &'a [Value<'a>], flags: u8) -> Value<'a> {
        Value::Array(self.bump.alloc(ArrayData { flags, items }))
    }
    /// Array from an arena vector (no copy).
    #[inline]
    pub fn array_from_vec<'a>(&'a self, v: BumpVec<'a, Value<'a>>, flags: u8) -> Value<'a> {
        self.array_from_slice(v.into_bump_slice(), flags)
    }
    /// Array from an iterator.
    pub fn array_from_iter<'a, I: IntoIterator<Item = Value<'a>>>(&'a self, it: I, flags: u8) -> Value<'a> {
        let v = BumpVec::from_iter_in(it, &self.bump);
        self.array_from_vec(v, flags)
    }
    /// The items of `a` (a non-array counts as one item) followed by those of `rest` (each
    /// array spliced, each other value pushed), as a new array with flags `fl`. When `a` is the
    /// most recent result of this function, the items are appended in place where there is
    /// spare capacity, and the buffer grows geometrically otherwise: accumulating an array with
    /// `$append` or `[$acc, x]` in a loop takes O(n) memory instead of O(n²) (module docs).
    pub(crate) fn append_values<'a>(&'a self, a: Value<'a>, rest: &[Value<'a>], fl: u8) -> Value<'a> {
        let count = |v: &Value<'a>| if v.is_array() { v.array_len() } else { 1 };
        let extra: usize = rest.iter().map(count).sum();
        let len_a = count(&a);
        let total = len_a.checked_add(extra).expect("capacity overflow");
        if let (Value::Array(ad), Some(t)) = (a, self.arr_tail.get()) {
            if !ad.items.is_empty()
                && std::ptr::eq(ad.items.as_ptr() as *const u8, t.ptr.as_ptr())
                && ad.items.len() == t.len
            {
                if total <= t.cap {
                    let base = t.ptr.as_ptr() as *mut Value<'a>;
                    let mut at = t.len;
                    for v in rest {
                        // SAFETY (all writes): `[t.len, total)` lies in the reserved, unreferenced
                        // spare capacity of the tail (module docs); every item is read before the
                        // write that may follow it, and items read from views of this buffer lie in
                        // `[0, t.len)`.
                        if v.is_array() {
                            for x in v.array_iter(self) {
                                unsafe { base.add(at).write(x) };
                                at += 1;
                            }
                        } else {
                            unsafe { base.add(at).write(*v) };
                            at += 1;
                        }
                    }
                    debug_assert_eq!(at, total);
                    self.arr_tail.set(Some(Tail { len: total, ..t }));
                    // SAFETY: `[0, total)` is initialised (the prefix and the items just written).
                    let items: &'a [Value<'a>] = unsafe { std::slice::from_raw_parts(base, total) };
                    return self.array_from_slice(items, fl);
                }
                let cap = total.saturating_mul(2).max(TAIL_MIN);
                return self.new_arr_tail(a, rest, total, cap, fl);
            }
        }
        self.new_arr_tail(a, rest, total, total, fl)
    }

    fn new_arr_tail<'a>(&'a self, a: Value<'a>, rest: &[Value<'a>], total: usize, cap: usize, fl: u8) -> Value<'a> {
        if total == 0 {
            return self.array(&[], fl);
        }
        let (ptr, cap) = self.alloc_tail_buffer::<Value<'a>>(total, cap);
        let base = ptr.as_ptr() as *mut Value<'a>;
        let mut at = 0;
        for v in std::iter::once(&a).chain(rest) {
            // SAFETY (all writes): a fresh allocation of `cap >= total` values; exactly `total` are written.
            if v.is_array() {
                for x in v.array_iter(self) {
                    unsafe { base.add(at).write(x) };
                    at += 1;
                }
            } else {
                unsafe { base.add(at).write(*v) };
                at += 1;
            }
        }
        debug_assert_eq!(at, total);
        self.arr_tail.set(Some(Tail { ptr, len: total, cap }));
        // SAFETY: `[0, total)` was just initialised.
        let items: &'a [Value<'a>] = unsafe { std::slice::from_raw_parts(base, total) };
        self.array_from_slice(items, fl)
    }

    /// jsonata `createSequence`: a flagged array holding `items`.
    pub fn sequence<'a>(&'a self, items: &[Value<'a>]) -> Value<'a> {
        self.array(items, flags::SEQUENCE)
    }
    /// jsonata `createSequence` from an iterator.
    pub fn sequence_from_iter<'a, I: IntoIterator<Item = Value<'a>>>(&'a self, it: I) -> Value<'a> {
        self.array_from_iter(it, flags::SEQUENCE)
    }
    /// Alias for [`sequence_from_iter`](Self::sequence_from_iter) matching the reference name.
    pub fn create_sequence<'a, I: IntoIterator<Item = Value<'a>>>(&'a self, it: I) -> Value<'a> {
        self.sequence_from_iter(it)
    }
    /// The same items with different flags (a new header; items are shared). Foreign arrays are
    /// materialised into a native array.
    pub fn with_flags<'a>(&'a self, v: Value<'a>, new_flags: u8) -> Value<'a> {
        match v {
            Value::Array(a) => self.array_from_slice(a.items, new_flags),
            _ if v.is_array() => self.array_from_iter(v.array_iter(self), new_flags),
            _ => v,
        }
    }
    /// Mark a sequence `keepSingleton` (the `[]` suffix). Non-arrays are wrapped in a one-item
    /// keep-singleton sequence; constructed (`cons`) non-sequence arrays are promoted into a new
    /// keep-singleton sequence containing them, as in jsonata.
    pub fn keep_singleton<'a>(&'a self, v: Value<'a>) -> Value<'a> {
        match v {
            Value::Array(a) if a.flags & flags::SEQUENCE != 0 => {
                self.array_from_slice(a.items, a.flags | flags::KEEP_SINGLETON)
            }
            Value::Array(a) if a.flags & flags::CONS != 0 => self.array(&[v], flags::SEQUENCE | flags::KEEP_SINGLETON),
            Value::Undefined => v,
            _ => self.array(&[v], flags::SEQUENCE | flags::KEEP_SINGLETON),
        }
    }
    /// jsonata `flatten`: deep-flatten nested arrays into a plain (unflagged) array. A non-array
    /// argument yields a one-element array. Crate-private: on pathological nesting it stops early
    /// and relies on the evaluation turning the recorded trip into `D1011`.
    #[allow(dead_code)]
    pub(crate) fn flatten<'a>(&'a self, v: Value<'a>) -> Value<'a> {
        let mut out = self.vec();
        self.flatten_into(v, &mut out);
        self.array_from_vec(out, 0)
    }
    /// Append the deep-flattened items of `v` to `out` (see [`flatten`](Self::flatten)).
    pub(crate) fn flatten_into<'a>(&'a self, v: Value<'a>, out: &mut BumpVec<'a, Value<'a>>) {
        if v.is_array() {
            if crate::runtime::budget::stop() {
                return;
            }
            for item in v.array_iter(self) {
                self.flatten_into(item, out);
            }
        } else {
            out.push(v);
        }
    }

    // ---- objects ----
    /// Object from `(key, value)` pairs in the given order. `Undefined` values are skipped (as
    /// in jsonata object construction) and duplicate keys keep the first position with the last value.
    /// Crate-private; native functions use [`Ctx::object_from_pairs`](crate::Ctx::object_from_pairs).
    pub(crate) fn object_from_pairs<'a>(&'a self, engine: &'a EngineInner, pairs: &[(&str, Value<'a>)]) -> Value<'a> {
        make_object(&self.bump, engine, pairs, true, true)
    }
    /// Object with the same keys (shape) as the native shared-shape object `like` and the given
    /// values, or `None` when `like` is not such an object (foreign, dictionary mode) or the
    /// length differs. No key hashing: used by `$clone` and `$transform`.
    pub fn object_like<'a>(&'a self, like: Value<'a>, values: &[Value<'a>]) -> Option<Value<'a>> {
        match like {
            Value::Object(o) if o.dict.is_none() && o.values.len() == values.len() => {
                let values = self.bump.alloc_slice_copy(values);
                Some(Value::Object(self.bump.alloc(ObjectData { shape: o.shape, values, dict: None })))
            }
            _ => None,
        }
    }
    /// `base` extended / overridden by the pairs of `update` (jsonata's transform merge), keeping
    /// `base`'s shape and adding only the new keys. `None` when either is not a native
    /// shared-shape object or the result would not fit a shared shape.
    pub(crate) fn object_merge<'a>(
        &'a self,
        engine: &'a EngineInner,
        base: Value<'a>,
        update: Value<'a>,
    ) -> Option<Value<'a>> {
        let (Value::Object(b), Value::Object(u)) = (base, update) else { return None };
        if b.dict.is_some() || u.dict.is_some() {
            return None;
        }
        let mut cur: &'a Shape = b.shape;
        let mut vals: BumpVec<'a, Value<'a>> = BumpVec::with_capacity_in(b.values.len() + u.values.len(), &self.bump);
        vals.extend_from_slice(b.values);
        for (i, &v) in u.values.iter().enumerate() {
            let k: &'a str = u.shape.names().get(i)?;
            match engine.shape_child_rt(cur, k) {
                Trans::Child(s) => {
                    cur = s;
                    vals.push(v);
                }
                Trans::Dup(slot) => vals[slot] = v,
                Trans::Full => return None,
            }
        }
        let values = vals.into_bump_slice();
        Some(Value::Object(self.bump.alloc(ObjectData { shape: cur, values, dict: None })))
    }
    /// Object with a precomputed shape (e.g. from the engine's `shape_for_keys`); `values[i]`
    /// is the value of the shape's key `i`. Panics if the lengths differ.
    pub fn object_with_shape<'a>(&'a self, shape: &'a Shape, values: &[Value<'a>]) -> Value<'a> {
        assert_eq!(shape.len(), values.len(), "shape/values length mismatch");
        let values = self.bump.alloc_slice_copy(values);
        Value::Object(self.bump.alloc(ObjectData { shape, values, dict: None }))
    }
}

/// # Safety
/// `ptr` points to `len` initialised bytes of valid UTF-8 in an arena allocation that lives for `'a`.
unsafe fn str_at<'a>(ptr: NonNull<u8>, len: usize) -> &'a str {
    // SAFETY: the caller's contract.
    unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(ptr.as_ptr(), len)) }
}

/// Build an object in `bump`: shared shape when possible, dictionary mode otherwise. `runtime`:
/// the object is built during evaluation, so it creates shapes only within the engine's
/// run-time budget.
pub(crate) fn make_object<'a>(
    bump: &'a Bump,
    engine: &'a EngineInner,
    pairs: &[(&str, Value<'a>)],
    skip_undefined: bool,
    runtime: bool,
) -> Value<'a> {
    // Too many keys for a shape: go to dictionary mode without walking (and creating) the first
    // `MAX_SHAPE_KEYS` transitions first, which would leave shapes behind that no object uses.
    if pairs.len() > MAX_SHAPE_KEYS
        && pairs.iter().filter(|p| !(skip_undefined && p.1.is_undefined())).count() > MAX_SHAPE_KEYS
    {
        return make_dict_object(bump, engine, pairs, skip_undefined);
    }
    let mut cur: &'a Shape = engine.root_shape();
    let mut vals: BumpVec<'a, Value<'a>> = BumpVec::with_capacity_in(pairs.len(), bump);
    let mut shared = true;
    for &(k, v) in pairs {
        if skip_undefined && v.is_undefined() {
            continue;
        }
        let t = if runtime { engine.shape_child_rt(cur, k) } else { engine.shape_child(cur, k) };
        match t {
            Trans::Child(s) => {
                cur = s;
                vals.push(v);
            }
            Trans::Dup(slot) => vals[slot] = v,
            Trans::Full => {
                shared = false;
                break;
            }
        }
    }
    if shared {
        let values = vals.into_bump_slice();
        return Value::Object(bump.alloc(ObjectData { shape: cur, values, dict: None }));
    }
    drop(vals);
    make_dict_object(bump, engine, pairs, skip_undefined)
}

fn make_dict_object<'a>(
    bump: &'a Bump,
    engine: &'a EngineInner,
    pairs: &[(&str, Value<'a>)],
    skip_undefined: bool,
) -> Value<'a> {
    // arena vectors, and a linear duplicate scan for small objects: no system allocation for the
    // typical small dictionary object
    let mut keys: BumpVec<'a, &'a str> = BumpVec::with_capacity_in(pairs.len(), bump);
    let mut vals: BumpVec<'a, Value<'a>> = BumpVec::with_capacity_in(pairs.len(), bump);
    let seed = engine.seed();
    const SCAN_MAX: usize = 16;
    // keys come from the input: the hash is seeded per engine
    let mut seen: Option<HashMap<&'a str, usize, KeyedBuild>> =
        (pairs.len() > SCAN_MAX).then(|| HashMap::with_capacity_and_hasher(pairs.len(), KeyedBuild(seed)));
    for &(k, v) in pairs {
        if skip_undefined && v.is_undefined() {
            continue;
        }
        let found = match &seen {
            Some(m) => m.get(k).copied(),
            None => keys.iter().position(|x| *x == k),
        };
        match found {
            Some(i) => vals[i] = v,
            None => {
                let kk: &'a str = bump.alloc_str(k);
                if let Some(m) = &mut seen {
                    m.insert(kk, keys.len());
                }
                keys.push(kk);
                vals.push(v);
            }
        }
    }
    let size = (keys.len() * 2).next_power_of_two().max(4);
    let index = bump.alloc_slice_fill_copy(size, DictKeys::EMPTY);
    let mask = size - 1;
    for (slot, k) in keys.iter().enumerate() {
        let mut i = (hash_str_seeded(seed, k) as usize) & mask;
        while index[i] != DictKeys::EMPTY {
            i = (i + 1) & mask;
        }
        index[i] = slot as u32;
    }
    let dict = bump.alloc(DictKeys { keys: keys.into_bump_slice(), index, seed });
    let values = vals.into_bump_slice();
    Value::Object(bump.alloc(ObjectData { shape: engine.dict_shape(), values, dict: Some(dict) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_and_arrays() {
        let a = Arena::new();
        let s = a.str("héllo");
        assert_eq!(s.as_str(), Some("héllo"));
        assert_eq!(s.str_char_len(), Some(5));
        assert_eq!(a.str("abc").str_char_len(), Some(3));
        let arr = a.array(&[Value::Number(1.0), s], flags::CONS);
        assert_eq!(arr.array_len(), 2);
        assert!(arr.is_cons());
        let seq = a.sequence_from_iter([Value::Null; 3]);
        assert!(seq.is_sequence());
        assert_eq!(a.sequence(&[]).collapse_sequence().is_undefined(), true);
        let one = a.sequence(&[Value::Number(4.0)]);
        assert_eq!(one.collapse_sequence().as_f64(), Some(4.0));
        assert!(a.keep_singleton(one).collapse_sequence().is_array());
        let nested =
            a.array(&[Value::Number(1.0), a.array(&[Value::Number(2.0), a.array(&[Value::Number(3.0)], 0)], 0)], 0);
        let flat = a.flatten(nested);
        let nums: Vec<f64> = flat.array_iter(&a).map(|v| v.as_f64().unwrap()).collect();
        assert_eq!(nums, vec![1.0, 2.0, 3.0]);
        assert_eq!(a.str_concat(&["a", "bc", "d"]).as_str(), Some("abcd"));
    }

    #[test]
    fn objects_shared_shape_and_dups() {
        let e = EngineInner::new();
        let a = Arena::new();
        let o1 = a.object_from_pairs(&e, &[("x", Value::Number(1.0)), ("y", Value::Number(2.0))]);
        let o2 =
            a.object_from_pairs(&e, &[("x", Value::Number(3.0)), ("y", Value::Undefined), ("y", Value::Number(4.0))]);
        match (o1, o2) {
            (Value::Object(p), Value::Object(q)) => assert!(std::ptr::eq(p.shape, q.shape)),
            _ => panic!(),
        }
        assert_eq!(o2.object_get("y", &a).as_f64(), Some(4.0));
        let o3 = a.object_from_pairs(&e, &[("x", Value::Number(1.0)), ("x", Value::Number(9.0))]);
        assert_eq!(o3.object_len(), 1);
        assert_eq!(o3.object_get("x", &a).as_f64(), Some(9.0));
        let keys: Vec<&str> = o1.object_iter(&a).map(|(k, _)| k).collect();
        assert_eq!(keys, ["x", "y"]);
    }

    #[test]
    fn dict_fallback() {
        let e = EngineInner::new();
        let a = Arena::new();
        let names: Vec<String> = (0..300).map(|i| format!("key{i}")).collect();
        let pairs: Vec<(&str, Value)> =
            names.iter().enumerate().map(|(i, k)| (k.as_str(), Value::Number(i as f64))).collect();
        let o = a.object_from_pairs(&e, &pairs);
        match o {
            Value::Object(d) => assert!(d.dict.is_some()),
            _ => panic!(),
        }
        assert_eq!(o.object_len(), 300);
        for (i, k) in names.iter().enumerate() {
            assert_eq!(o.object_get(k, &a).as_f64(), Some(i as f64));
            let sym = e.intern(k);
            assert_eq!(o.object_get_sym(sym, k, &a).as_f64(), Some(i as f64));
        }
        assert!(o.object_get("zzz", &a).is_undefined());
        let order: Vec<&str> = o.object_iter(&a).map(|(k, _)| k).collect();
        assert_eq!(order, names.iter().map(|s| s.as_str()).collect::<Vec<_>>());
    }

    /// Wide objects leave no shapes behind, and keys chosen to collide under the
    /// unseeded hash do not collide in a dictionary index.
    // Not under Miri: finding the 2,000 colliding keys takes about 8 million formatted hashes
    // (hours there), and what it checks is hash quality, not the soundness of `unsafe` code.
    #[test]
    #[cfg_attr(miri, ignore)]
    fn wide_objects_and_colliding_keys() {
        let e = EngineInner::new();
        let a = Arena::new();
        // keys whose unkeyed Fx hashes (the hash used before the fix) share the low 12 bits (the
        // index mask of a 2000-key object)
        let mut keys = Vec::new();
        let mut n = 0u64;
        while keys.len() < 2000 {
            let k = format!("k{n}");
            if crate::runtime::shape::fx_hash_str(&k) & 0xfff == 0 {
                keys.push(k);
            }
            n += 1;
        }
        let pairs: Vec<(&str, Value)> =
            keys.iter().enumerate().map(|(i, k)| (k.as_str(), Value::Number(i as f64))).collect();
        let before = e.stats();
        let o = a.object_from_pairs(&e, &pairs);
        assert_eq!(e.stats().shapes, before.shapes, "a wide object creates no shapes");
        assert_eq!(e.stats().symbols, before.symbols, "nor symbols");
        let Value::Object(d) = o else { panic!() };
        let dict = d.dict.unwrap();
        // longest probe sequence: with the seeded hash it stays short
        let mask = dict.index.len() - 1;
        let mut worst = 0;
        for k in &keys {
            let mut i = (hash_str_seeded(dict.seed, k) as usize) & mask;
            let mut probes = 1;
            while dict.keys[dict.index[i] as usize] != k.as_str() {
                i = (i + 1) & mask;
                probes += 1;
            }
            worst = worst.max(probes);
        }
        // (about 2000 with the unkeyed hash, 575 with a seeded Fx state)
        assert!(worst < 150, "longest probe {worst}");
        for (i, k) in keys.iter().enumerate() {
            assert_eq!(o.object_get(k, &a).as_f64(), Some(i as f64));
        }
        // with 129 pairs of which some are undefined, the object still fits a shape
        let mut p2: Vec<(&str, Value)> = pairs[..MAX_SHAPE_KEYS].to_vec();
        p2.push(("u", Value::Undefined));
        let Value::Object(d2) = a.object_from_pairs(&e, &p2) else { panic!() };
        assert!(d2.dict.is_none());
    }

    #[test]
    fn cached_field_read() {
        let e = EngineInner::new();
        let a = Arena::new();
        let o = a.object_from_pairs(&e, &[("p", Value::Number(1.0)), ("q", Value::Number(2.0))]);
        let c = crate::runtime::shape::FieldCache::new();
        let q = e.intern("q");
        assert_eq!(o.object_get_cached(&c, q, "q", &a).as_f64(), Some(2.0));
        assert_eq!(o.object_get_cached(&c, q, "q", &a).as_f64(), Some(2.0));
        let other = a.object_from_pairs(&e, &[("q", Value::Number(7.0))]);
        assert_eq!(other.object_get_cached(&c, q, "q", &a).as_f64(), Some(7.0));
        let c2 = crate::runtime::shape::FieldCache::new();
        assert!(other.object_get_cached(&c2, e.intern("zz"), "zz", &a).is_undefined());
    }
}
