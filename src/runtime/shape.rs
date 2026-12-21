//! Interner, shapes, inline-cache cell and the engine storage that owns them (SPEC D3, D12, D16).
//!
//! # Unsafe
//! Shapes are owned by the engine (`EngineInner`) and are never freed or moved until the engine is dropped.
//! `&'a Shape` references handed out for `&'a EngineInner` are produced by dereferencing raw
//! pointers (the only way to express "owned by a table that grows"); every such block carries a
//! SAFETY comment. Everything else in this module is safe Rust.

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{BuildHasher, BuildHasherDefault, Hasher};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

/// Interned object key. Owned by an engine.
pub type Symbol = u32;

/// Shape id reserved for dictionary-mode objects. Never cached.
pub const DICT_SHAPE_ID: u32 = u32::MAX;
/// Id of the empty root shape.
pub const ROOT_SHAPE_ID: u32 = 1;
/// Objects with more keys than this fall back to dictionary mode (D3). Such objects never walk
/// the shape transitions, so a wide object does not leave shapes behind.
pub const MAX_SHAPE_KEYS: usize = 128;
/// Keys longer than this (in bytes) never become part of a shape (their object uses dictionary
/// mode) and are never interned at ingest, so long hostile keys cannot fill the engine.
pub const MAX_SHAPE_KEY_BYTES: usize = 256;
/// Once the engine owns this many shapes, new transitions fall back to dictionary mode.
pub const MAX_SHAPES: usize = 1 << 16;
/// Budget of key slots over all shapes (each shape stores its whole key list, about 20 to 32
/// bytes per key): bounds the shape table at roughly 32 MiB. Past it, as past [`MAX_SHAPES`],
/// new transitions fall back to dictionary mode.
pub const MAX_SHAPE_SLOTS: usize = 1 << 20;
/// Once the interner holds this many symbols, ingest keys fall back to dictionary mode.
pub const MAX_INGEST_SYMBOLS: usize = 1 << 20;
/// Once the interned names take this many bytes, ingest keys fall back to dictionary mode.
pub const MAX_INGEST_SYMBOL_BYTES: usize = 1 << 25;
/// Hard cap on symbols for every other source (field names of compiled expressions, `$eval`
/// code, `EngineInner::intern`). Past it, an unknown name gets [`NO_SYMBOL`].
pub const MAX_SYMBOLS: usize = 1 << 21;
/// Hard cap on the bytes of all interned names (see [`MAX_SYMBOLS`]).
pub const MAX_SYMBOL_BYTES: usize = 1 << 26;
/// Symbol of a name that could not be interned because the interner is full. No shape contains
/// it, so a field read through it finds nothing in shared-shape objects, which is correct: the
/// ingest caps are lower than the hard caps, so once the hard cap is reached no shape can gain
/// a new key (dictionary-mode objects are read by name and are unaffected).
pub const NO_SYMBOL: Symbol = u32::MAX;
const _: () = assert!(MAX_INGEST_SYMBOLS <= MAX_SYMBOLS && MAX_INGEST_SYMBOL_BYTES <= MAX_SYMBOL_BYTES);
/// Shapes that objects built *during evaluation* may add to an engine: keys
/// computed from data (`{$string(id): x}`, `$merge`, group-by results, ...) would otherwise add
/// permanent shapes and symbols to the shared engine and could fill its table for every tenant.
/// Past this budget such objects follow existing transitions only and otherwise use dictionary
/// mode (same results; slower field reads). Ingest and compiled constant-key constructors are
/// not limited by it.
pub const MAX_RUNTIME_SHAPES: usize = 4096;
/// Shapes with at most this many keys use a linear scan for lookup.
const LINEAR_LIMIT: usize = 8;

// ---------------------------------------------------------------------------------------------
// Fast non-cryptographic hasher (Fx-style)
// ---------------------------------------------------------------------------------------------

/// Fx-style hasher for internal integer keys (shape ids, symbols, slots), and, with a secret
/// initial state ([`SeededFxBuild`]), for the per-thread transition cache, the one map of input
/// keys on the hot ingest path. A seeded state rules out the precomputed full collisions that
/// unseeded Fx allows (and that hashbrown's tag bytes cannot filter), and the cache is bounded;
/// the open-addressing dictionary index and the interner use the stronger [`KeyedHasher`].
#[derive(Default, Clone, Copy)]
pub struct FxHasher {
    h: u64,
}
const FX_K: u64 = 0x517c_c1b7_2722_0a95;
impl FxHasher {
    #[inline]
    fn add(&mut self, w: u64) {
        self.h = (self.h.rotate_left(5) ^ w).wrapping_mul(FX_K);
    }
}
impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut b = bytes;
        while b.len() >= 8 {
            self.add(u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]));
            b = &b[8..];
        }
        if b.len() >= 4 {
            self.add(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64);
            b = &b[4..];
        }
        for &x in b {
            self.add(x as u64);
        }
    }
    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.add(i as u64);
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.add(i as u64);
    }
    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.add(i);
    }
    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.add(i as u64);
    }
    #[inline]
    fn finish(&self) -> u64 {
        // Final avalanche so the low bits (used for table masks) are well mixed.
        let x = self.h;
        (x ^ (x >> 29)).wrapping_mul(0xbf58_476d_1ce4_e5b9) ^ (x >> 32)
    }
}
pub type FxBuild = BuildHasherDefault<FxHasher>;

/// Keyed hasher for strings that come from input data (object keys): dictionary-mode objects
/// (open addressing with linear probing, where one object with colliding keys would be
/// quadratic) and the interner. Each step is a folded 64x64->128 multiplication by
/// a secret odd multiplier, after xoring the word into a secret state (the construction of
/// foldhash / aHash's fallback): colliding keys cannot be computed without the key, which is
/// drawn at random per engine. A little slower than Fx, so the hot transition cache uses seeded
/// Fx instead. Not a cryptographic hash.
#[derive(Clone, Copy)]
pub struct KeyedHasher {
    s: u64,
    k: u64,
}

#[inline(always)]
fn fold_mul(a: u64, b: u64) -> u64 {
    let p = (a as u128).wrapping_mul(b as u128);
    (p as u64) ^ ((p >> 64) as u64)
}

impl KeyedHasher {
    #[inline]
    pub fn new(seed: u64) -> Self {
        KeyedHasher { s: seed, k: (seed.rotate_left(29) ^ 0x9e37_79b9_7f4a_7c15) | 1 }
    }
    #[inline(always)]
    fn mix(&mut self, w: u64) {
        self.s = fold_mul(self.s ^ w, self.k);
    }
}

impl Hasher for KeyedHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        // the length first, so zero padding of the last word is unambiguous
        self.mix(bytes.len() as u64 ^ 0xa076_1d64_78bd_642f);
        let mut b = bytes;
        while b.len() >= 8 {
            self.mix(u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]));
            b = &b[8..];
        }
        if !b.is_empty() {
            let mut w = [0u8; 8];
            w[..b.len()].copy_from_slice(b);
            self.mix(u64::from_le_bytes(w));
        }
    }
    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.mix(i as u64);
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.mix(i as u64);
    }
    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.mix(i);
    }
    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.mix(i as u64);
    }
    #[inline]
    fn finish(&self) -> u64 {
        fold_mul(self.s ^ 0xe703_7ed1_a0b4_28db, self.k.rotate_left(17) | 1)
    }
}

/// [`KeyedHasher`] factory (one secret seed per engine).
#[derive(Clone, Copy)]
pub struct KeyedBuild(pub(crate) u64);
impl BuildHasher for KeyedBuild {
    type Hasher = KeyedHasher;
    #[inline]
    fn build_hasher(&self) -> KeyedHasher {
        KeyedHasher::new(self.0)
    }
}

/// [`FxHasher`] factory with a secret initial state (one per engine); see [`FxHasher`].
#[derive(Clone, Copy)]
pub struct SeededFxBuild(pub(crate) u64);
impl BuildHasher for SeededFxBuild {
    type Hasher = FxHasher;
    #[inline]
    fn build_hasher(&self) -> FxHasher {
        FxHasher { h: self.0 }
    }
}

/// Keyed hash of a key string (dictionary-mode objects).
#[inline]
pub fn hash_str_seeded(seed: u64, s: &str) -> u64 {
    let mut h = KeyedHasher::new(seed);
    h.write(s.as_bytes());
    h.finish()
}

/// Unkeyed Fx hash of a string: what dictionary objects used before the keyed hash (kept for the
/// regression test that builds keys colliding under it).
#[cfg(test)]
pub(crate) fn fx_hash_str(s: &str) -> u64 {
    let mut h = FxHasher::default();
    h.write(s.as_bytes());
    h.finish()
}

/// A random seed from the standard library's per-process randomness (no extra dependency).
pub(crate) fn random_seed() -> u64 {
    std::collections::hash_map::RandomState::new().hash_one(0x9e37_79b9_7f4a_7c15u64)
}

// ---------------------------------------------------------------------------------------------
// Interner
// ---------------------------------------------------------------------------------------------

struct InternerInner {
    map: HashMap<Arc<str>, Symbol, KeyedBuild>,
    names: Vec<Arc<str>>,
    /// total bytes of `names`
    bytes: usize,
}

/// Thread-safe string interner. Symbols are dense `u32`s starting at 0. Bounded: see
/// [`MAX_SYMBOLS`] and [`MAX_SYMBOL_BYTES`].
pub struct Interner {
    inner: RwLock<InternerInner>,
}

impl Default for Interner {
    fn default() -> Self {
        Self::new()
    }
}

impl Interner {
    /// An empty interner with a random hash seed.
    pub fn new() -> Self {
        Interner {
            inner: RwLock::new(InternerInner {
                map: HashMap::with_hasher(KeyedBuild(random_seed())),
                names: Vec::new(),
                bytes: 0,
            }),
        }
    }

    /// Intern `s`, returning its symbol (allocating one if new), or [`NO_SYMBOL`] when `s` is new
    /// and the interner is full.
    pub fn intern(&self, s: &str) -> Symbol {
        self.intern_arc(s, MAX_SYMBOLS, MAX_SYMBOL_BYTES).map(|p| p.0).unwrap_or(NO_SYMBOL)
    }

    /// Intern with caps on the total symbol count and name bytes; `None` if `s` is new and a
    /// cap would be exceeded.
    pub fn intern_arc(&self, s: &str, cap: usize, cap_bytes: usize) -> Option<(Symbol, Arc<str>)> {
        let fits = |g: &InternerInner| {
            g.names.len() < cap.min(MAX_SYMBOLS) && g.bytes.saturating_add(s.len()) <= cap_bytes.min(MAX_SYMBOL_BYTES)
        };
        {
            let g = self.inner.read().unwrap_or_else(|e| e.into_inner());
            if let Some((name, &sym)) = g.map.get_key_value(s) {
                return Some((sym, name.clone()));
            }
            if !fits(&g) {
                return None;
            }
        }
        let mut g = self.inner.write().unwrap_or_else(|e| e.into_inner());
        if let Some((name, &sym)) = g.map.get_key_value(s) {
            return Some((sym, name.clone()));
        }
        if !fits(&g) {
            return None;
        }
        let sym = g.names.len() as Symbol;
        let name: Arc<str> = Arc::from(s);
        g.names.push(name.clone());
        g.bytes += s.len();
        g.map.insert(name.clone(), sym);
        Some((sym, name))
    }

    /// Total bytes of the interned names.
    pub fn bytes(&self) -> usize {
        self.inner.read().unwrap_or_else(|e| e.into_inner()).bytes
    }

    /// Look a string up without interning it.
    pub fn lookup(&self, s: &str) -> Option<Symbol> {
        self.inner.read().unwrap_or_else(|e| e.into_inner()).map.get(s).copied()
    }

    /// Name of a symbol.
    pub fn name(&self, sym: Symbol) -> Option<Arc<str>> {
        self.inner.read().unwrap_or_else(|e| e.into_inner()).names.get(sym as usize).cloned()
    }

    pub fn len(&self) -> usize {
        self.inner.read().unwrap_or_else(|e| e.into_inner()).names.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

// ---------------------------------------------------------------------------------------------
// Shape
// ---------------------------------------------------------------------------------------------

/// Ordered key list shared by all objects that have exactly these keys in this order.
#[derive(Debug)]
pub struct Shape {
    id: u32,
    /// id of the engine that owns the shape (ids and symbols are per engine)
    engine: u64,
    syms: Box<[Symbol]>,
    names: Box<[Arc<str>]>,
    /// `(symbol, slot)` sorted by symbol; empty when `len <= LINEAR_LIMIT`.
    sorted_syms: Box<[(Symbol, u32)]>,
    /// Slots sorted by key name; empty when `len <= LINEAR_LIMIT`.
    sorted_names: Box<[u32]>,
}

impl Shape {
    fn root(engine: u64) -> Shape {
        Shape {
            id: ROOT_SHAPE_ID,
            engine,
            syms: Box::new([]),
            names: Box::new([]),
            sorted_syms: Box::new([]),
            sorted_names: Box::new([]),
        }
    }

    fn dict(engine: u64) -> Shape {
        Shape { id: DICT_SHAPE_ID, ..Shape::root(engine) }
    }

    fn child(&self, id: u32, sym: Symbol, name: Arc<str>) -> Shape {
        let mut syms = self.syms.to_vec();
        syms.push(sym);
        let mut names = self.names.to_vec();
        names.push(name);
        let (mut sorted_syms, mut sorted_names) = (Vec::new(), Vec::new());
        if syms.len() > LINEAR_LIMIT {
            sorted_syms = syms.iter().enumerate().map(|(i, &s)| (s, i as u32)).collect();
            sorted_syms.sort_unstable();
            sorted_names = (0..syms.len() as u32).collect();
            sorted_names.sort_unstable_by(|&a, &b| names[a as usize].cmp(&names[b as usize]));
        }
        Shape {
            id,
            engine: self.engine,
            syms: syms.into_boxed_slice(),
            names: names.into_boxed_slice(),
            sorted_syms: sorted_syms.into_boxed_slice(),
            sorted_names: sorted_names.into_boxed_slice(),
        }
    }

    /// Byte offset of the id inside a `Shape` (for generated code; checked by a probe at start-up).
    #[allow(dead_code)]
    pub(crate) const ID_OFFSET: usize = std::mem::offset_of!(Shape, id);

    /// Unique id (never 0; [`DICT_SHAPE_ID`] for the dictionary pseudo-shape).
    #[inline]
    pub fn id(&self) -> u32 {
        self.id
    }

    /// Id of the engine the shape belongs to (shape ids and key symbols are per engine).
    #[inline]
    pub(crate) fn engine_id(&self) -> u64 {
        self.engine
    }
    #[inline]
    pub fn len(&self) -> usize {
        self.syms.len()
    }
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.syms.is_empty()
    }
    #[inline]
    pub fn is_dict(&self) -> bool {
        self.id == DICT_SHAPE_ID
    }
    pub fn symbols(&self) -> &[Symbol] {
        &self.syms
    }
    pub fn names(&self) -> &[Arc<str>] {
        &self.names
    }

    /// Slot of `sym`, if present.
    #[inline]
    pub fn lookup(&self, sym: Symbol) -> Option<usize> {
        if self.sorted_syms.is_empty() {
            self.syms.iter().position(|&s| s == sym)
        } else {
            self.sorted_syms.binary_search_by_key(&sym, |&(s, _)| s).ok().map(|i| self.sorted_syms[i].1 as usize)
        }
    }

    /// Slot of the key named `key`, if present.
    pub fn lookup_name(&self, key: &str) -> Option<usize> {
        if self.sorted_names.is_empty() {
            self.names.iter().position(|n| &**n == key)
        } else {
            self.sorted_names
                .binary_search_by(|&slot| (*self.names[slot as usize]).cmp(key))
                .ok()
                .map(|i| self.sorted_names[i] as usize)
        }
    }
}

/// Result of extending a shape with one more key.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum Trans<'a> {
    /// The key is new: objects continue with this shape.
    Child(&'a Shape),
    /// The key already exists at this slot (duplicate key, last wins).
    Dup(usize),
    /// Sharing is not possible (too many keys / shapes / symbols): use dictionary mode.
    Full,
}

// ---------------------------------------------------------------------------------------------
// Inline cache
// ---------------------------------------------------------------------------------------------

/// Monomorphic `(shape id, slot)` inline cache for one compiled field-access site. Races are
/// benign: a torn view is impossible (single 64-bit atomic) and a stale entry only costs a miss.
#[derive(Debug, Default)]
pub struct FieldCache(AtomicU64);

impl FieldCache {
    pub const fn new() -> Self {
        FieldCache(AtomicU64::new(0))
    }
    /// Address of the packed `(shape id << 32 | slot)` word, for generated code that checks the
    /// cache inline. Plain loads of it are fine: races on the cache are benign. (Formally such a
    /// load sits outside the Rust memory model; on every host the JIT enables an aligned 64-bit
    /// load is single-copy atomic, i.e. a relaxed atomic load, so it cannot tear, and a stale
    /// value only causes a miss whose slot is still bounds-checked.)
    #[allow(dead_code)]
    pub(crate) fn word_ptr(&self) -> *const u64 {
        self.0.as_ptr() as *const u64
    }
    /// Cached slot for objects of shape `shape_id`.
    #[inline]
    pub fn get(&self, shape_id: u32) -> Option<usize> {
        let v = self.0.load(Ordering::Relaxed);
        if (v >> 32) as u32 == shape_id {
            Some((v & 0xffff_ffff) as usize)
        } else {
            None
        }
    }
    /// Record that objects of `shape_id` keep the field at `slot`. Dictionary shapes are never cached.
    #[inline]
    pub fn set(&self, shape_id: u32, slot: usize) {
        if shape_id != DICT_SHAPE_ID && shape_id != 0 {
            self.0.store(((shape_id as u64) << 32) | slot as u64, Ordering::Relaxed);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Engine storage
// ---------------------------------------------------------------------------------------------

struct ShapePtr(NonNull<Shape>);
// SAFETY: the pointee is a heap `Shape` that is immutable after creation and only freed in
// `ShapeTable::drop`; `Shape` itself is `Send + Sync`.
unsafe impl Send for ShapePtr {}
// SAFETY: see the `Send` impl above.
unsafe impl Sync for ShapePtr {}

#[derive(Default)]
struct ShapeTableInner {
    /// Shapes with id >= 2; shape `id` lives at index `id - 2`.
    shapes: Vec<ShapePtr>,
    trans: HashMap<(u32, Symbol), usize, FxBuild>,
    /// key slots over all shapes (see [`MAX_SHAPE_SLOTS`])
    slots: usize,
    /// shapes created for objects built during evaluation (see [`MAX_RUNTIME_SHAPES`])
    runtime: usize,
}

struct ShapeTable {
    inner: Mutex<ShapeTableInner>,
    /// Set once [`MAX_SHAPES`] or [`MAX_SHAPE_SLOTS`] is reached; from then on ingest no longer
    /// interns new keys (only existing transitions are followed).
    full: AtomicBool,
    /// [`MAX_RUNTIME_SHAPES`] is reached (objects built during evaluation create no more shapes)
    runtime_full: AtomicBool,
}

impl Drop for ShapeTable {
    fn drop(&mut self) {
        let g = self.inner.get_mut().unwrap_or_else(|e| e.into_inner());
        for p in g.shapes.drain(..) {
            // SAFETY: every pointer came from `Box::into_raw` in `shape_child_slow` and is
            // freed exactly once, here; no `&Shape` can outlive the engine (see `EngineInner`).
            drop(unsafe { Box::from_raw(p.0.as_ptr()) });
        }
    }
}

static ENGINE_IDS: AtomicU64 = AtomicU64::new(1);

/// Shared, thread-safe engine storage: interner + shape table. `Documents` and results keep an
/// `Arc<EngineInner>` alive so that every `&Shape` inside a `Value` stays valid.
pub(crate) struct EngineInner {
    id: u64,
    /// hash seed of the maps keyed by input strings (dictionary objects, transition cache)
    seed: u64,
    pub(crate) interner: Interner,
    root: Shape,
    dict: Shape,
    shapes: ShapeTable,
    /// compiler-owned state: registered native functions and the `$eval` cache
    pub(crate) ext: crate::compile::EngineExt,
}

/// Size of an engine's shared tables (see [`Engine::stats`](crate::Engine::stats)).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct EngineStats {
    /// Shared shapes, the root included (at most [`MAX_SHAPES`]).
    pub shapes: usize,
    /// Key slots over all shapes (at most [`MAX_SHAPE_SLOTS`]).
    pub shape_slots: usize,
    /// The shape table reached a cap: objects with new key sets now use dictionary mode.
    pub shapes_full: bool,
    /// Interned names (at most [`MAX_SYMBOLS`]).
    pub symbols: usize,
    /// Bytes of the interned names (at most [`MAX_SYMBOL_BYTES`]).
    pub symbol_bytes: usize,
    /// Shapes created for objects built during evaluation (at most [`MAX_RUNTIME_SHAPES`];
    /// included in `shapes`).
    pub runtime_shapes: usize,
}

#[derive(Clone, Copy)]
enum Cached {
    Child(NonNull<Shape>),
    Dup(u32),
}

/// Transition cache of one engine on one thread: `(parent shape id, seeded hash of the key)` ->
/// transition. No key bytes are stored (about 32 bytes per entry instead of
/// 150+, no allocation per entry); a hit is confirmed against the key name the shape itself
/// holds, and a hash collision is just a miss.
struct TEntry {
    engine_id: u64,
    seed: u64,
    map: HashMap<(u32, u64), Cached, FxBuild>,
}

/// The transition caches of the last few engines used on this thread, most recent first.
#[derive(Default)]
struct TCache {
    engines: Vec<TEntry>,
    /// [`DROPPED`] when this thread last purged the caches of dropped engines
    epoch: u64,
}

/// Bumped whenever an engine is dropped: threads then purge that engine's transition cache the
/// next time they miss (the dropping thread purges at once), so an engine dropped on another
/// thread does not keep its entries alive on this one.
static DROPPED: AtomicU64 = AtomicU64::new(0);
/// Ids of the live engines (for the purge above).
static LIVE: Mutex<Vec<u64>> = Mutex::new(Vec::new());

fn live_engines() -> std::sync::MutexGuard<'static, Vec<u64>> {
    LIVE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Seeded Fx hash of a key, the transition cache's key.
#[inline]
fn key_hash(seed: u64, key: &str) -> u64 {
    let mut h = FxHasher { h: seed };
    h.write(key.as_bytes());
    h.finish()
}

impl TCache {
    /// The cache of engine `id`, moved to the front; `None` if this thread has none.
    #[inline]
    fn get(&mut self, id: u64) -> Option<&mut TEntry> {
        // the common case: the engine used last
        if self.engines.first().is_some_and(|e| e.engine_id == id) {
            return self.engines.first_mut();
        }
        let i = self.engines.iter().position(|e| e.engine_id == id)?;
        if i != 0 {
            self.engines[..=i].rotate_right(1);
        }
        self.engines.first_mut()
    }
    fn get_or_insert(&mut self, id: u64, seed: u64) -> &mut TEntry {
        let epoch = DROPPED.load(Ordering::Acquire);
        if epoch != self.epoch {
            self.epoch = epoch;
            let live = live_engines();
            self.engines.retain(|e| live.contains(&e.engine_id));
        }
        match self.engines.iter().position(|e| e.engine_id == id) {
            Some(0) => {}
            Some(i) => self.engines[..=i].rotate_right(1),
            None => {
                if self.engines.len() >= TCACHE_ENGINES {
                    self.engines.pop();
                }
                self.engines.insert(0, TEntry { engine_id: id, seed, map: HashMap::default() });
            }
        }
        &mut self.engines[0]
    }
}

/// Entries per engine and thread before that engine's cache is cleared (about 0.5 MiB).
const TCACHE_MAX_ENTRIES: usize = 1 << 13;
/// Engines whose transitions a thread caches at once (per-tenant engines on a shared pool).
const TCACHE_ENGINES: usize = 4;

thread_local! {
    /// Per-thread shape-transition caches of the last [`TCACHE_ENGINES`] engines used on this
    /// thread. A pure cache (no semantic state): it makes steady-state ingest lock-free. Entries
    /// of an engine are only read while its id matches, and ids are never reused, so entries of
    /// a dropped engine are never dereferenced (they are removed on the dropping thread and
    /// evicted elsewhere).
    static TCACHE: RefCell<TCache> = RefCell::new(TCache::default());
}

impl Drop for EngineInner {
    fn drop(&mut self) {
        let id = self.id;
        // the thread may be tearing down its thread-locals; then there is nothing to free
        let _ = TCACHE.try_with(|c| {
            if let Ok(mut c) = c.try_borrow_mut() {
                c.engines.retain(|e| e.engine_id != id);
            }
        });
        live_engines().retain(|&e| e != id);
        DROPPED.fetch_add(1, Ordering::Release);
    }
}

impl Default for EngineInner {
    fn default() -> Self {
        Self::new()
    }
}

impl EngineInner {
    pub fn new() -> Self {
        let id = ENGINE_IDS.fetch_add(1, Ordering::Relaxed);
        live_engines().push(id);
        EngineInner {
            id,
            seed: random_seed(),
            interner: Interner::new(),
            root: Shape::root(id),
            dict: Shape::dict(id),
            shapes: ShapeTable {
                inner: Mutex::new(ShapeTableInner::default()),
                full: AtomicBool::new(false),
                runtime_full: AtomicBool::new(false),
            },
            ext: Default::default(),
        }
    }

    /// Process-unique engine id.
    pub fn id(&self) -> u64 {
        self.id
    }
    /// Hash seed for maps keyed by input strings.
    #[inline]
    pub(crate) fn seed(&self) -> u64 {
        self.seed
    }
    /// Sizes of the shared tables.
    pub fn stats(&self) -> EngineStats {
        let (shapes, shape_slots, runtime_shapes) = {
            let g = self.shapes.inner.lock().unwrap_or_else(|e| e.into_inner());
            (1 + g.shapes.len(), g.slots, g.runtime)
        };
        EngineStats {
            shapes,
            shape_slots,
            shapes_full: self.shapes.full.load(Ordering::Relaxed),
            symbols: self.interner.len(),
            symbol_bytes: self.interner.bytes(),
            runtime_shapes,
        }
    }
    pub fn intern(&self, s: &str) -> Symbol {
        self.interner.intern(s)
    }
    #[allow(dead_code)] // kept for tests and tooling (crate-private)
    pub fn symbol_name(&self, sym: Symbol) -> Option<Arc<str>> {
        self.interner.name(sym)
    }
    /// The empty shape every object chain starts from.
    pub fn root_shape(&self) -> &Shape {
        &self.root
    }
    /// Pseudo-shape carried by dictionary-mode objects.
    pub fn dict_shape(&self) -> &Shape {
        &self.dict
    }
    /// Number of shared shapes created so far (including the root).
    #[allow(dead_code)] // kept for tests and tooling (crate-private)
    pub fn shape_count(&self) -> usize {
        1 + self.shapes.inner.lock().unwrap_or_else(|e| e.into_inner()).shapes.len()
    }

    /// Shape by id (takes the table lock; not for hot paths).
    #[allow(dead_code)] // kept for tests and tooling (crate-private)
    pub fn shape_by_id(&self, id: u32) -> Option<&Shape> {
        if id == ROOT_SHAPE_ID {
            return Some(&self.root);
        }
        if id == DICT_SHAPE_ID {
            return Some(&self.dict);
        }
        let g = self.shapes.inner.lock().unwrap_or_else(|e| e.into_inner());
        let p = g.shapes.get((id as usize).checked_sub(2)?)?.0;
        // SAFETY: the Box behind `p` is never freed or moved before `self` is dropped, and the
        // returned reference borrows `self`.
        Some(unsafe { &*p.as_ptr() })
    }

    /// Extend `parent` by `key` (ingest, compiled constructors). Steady state is lock-free via a
    /// per-thread cache.
    #[inline]
    pub fn shape_child<'a>(&'a self, parent: &'a Shape, key: &str) -> Trans<'a> {
        self.shape_child_in(parent, key, false)
    }

    /// [`shape_child`](Self::shape_child) for objects built during evaluation: creates shapes
    /// only within [`MAX_RUNTIME_SHAPES`].
    #[inline]
    pub(crate) fn shape_child_rt<'a>(&'a self, parent: &'a Shape, key: &str) -> Trans<'a> {
        self.shape_child_in(parent, key, true)
    }

    fn shape_child_in<'a>(&'a self, parent: &'a Shape, key: &str, runtime: bool) -> Trans<'a> {
        let h = key_hash(self.seed, key);
        let hit = TCACHE.with(|c| {
            let mut c = c.borrow_mut();
            let e = c.get(self.id)?;
            e.map.get(&(parent.id, h)).copied()
        });
        match hit {
            Some(Cached::Child(p)) => {
                // SAFETY: cache entries are only created for this engine id (checked above; ids
                // are never reused), so the pointer refers to a shape owned by `self`, which
                // outlives 'a.
                let s: &'a Shape = unsafe { &*p.as_ptr() };
                if s.names.last().is_some_and(|n| &**n == key) {
                    return Trans::Child(s);
                }
            }
            Some(Cached::Dup(slot)) => {
                if parent.names.get(slot as usize).is_some_and(|n| &**n == key) {
                    return Trans::Dup(slot as usize);
                }
            }
            None => {}
        }
        let r = self.shape_child_slow(parent, key, runtime);
        let cached = match r {
            Trans::Child(s) => Some(Cached::Child(NonNull::from(s))),
            Trans::Dup(s) => Some(Cached::Dup(s as u32)),
            Trans::Full => None,
        };
        if let Some(cv) = cached {
            TCACHE.with(|c| {
                let mut c = c.borrow_mut();
                let e = c.get_or_insert(self.id, self.seed);
                debug_assert_eq!(e.seed, self.seed);
                if e.map.len() >= TCACHE_MAX_ENTRIES {
                    e.map.clear();
                }
                e.map.insert((parent.id, h), cv);
            });
        }
        r
    }

    fn shape_child_slow<'a>(&'a self, parent: &'a Shape, key: &str, runtime: bool) -> Trans<'a> {
        if let Some(slot) = parent.lookup_name(key) {
            return Trans::Dup(slot);
        }
        if parent.len() >= MAX_SHAPE_KEYS || parent.is_dict() || key.len() > MAX_SHAPE_KEY_BYTES {
            return Trans::Full;
        }
        // Once the table is full only existing transitions can be followed: a new key would
        // only be interned to be thrown away, so it is not interned at all.
        // run-time objects past their budget, like everything once the table is full, only
        // follow existing transitions
        let full =
            self.shapes.full.load(Ordering::Relaxed) || (runtime && self.shapes.runtime_full.load(Ordering::Relaxed));
        let (sym, name) = if full {
            match self.interner.lookup(key) {
                Some(sym) => (sym, None),
                None => return Trans::Full,
            }
        } else {
            match self.interner.intern_arc(key, MAX_INGEST_SYMBOLS, MAX_INGEST_SYMBOL_BYTES) {
                Some((sym, name)) => (sym, Some(name)),
                None => return Trans::Full,
            }
        };
        let mut g = self.shapes.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&idx) = g.trans.get(&(parent.id, sym)) {
            let p = g.shapes[idx].0;
            // SAFETY: see `shape_by_id`.
            return Trans::Child(unsafe { &*p.as_ptr() });
        }
        let Some(name) = name else { return Trans::Full };
        if runtime && g.runtime >= MAX_RUNTIME_SHAPES {
            self.shapes.runtime_full.store(true, Ordering::Relaxed);
            return Trans::Full;
        }
        if g.shapes.len() + 1 >= MAX_SHAPES || g.slots + parent.len() + 1 > MAX_SHAPE_SLOTS {
            self.shapes.full.store(true, Ordering::Relaxed);
            return Trans::Full;
        }
        let id = g.shapes.len() as u32 + 2;
        let child = Box::new(parent.child(id, sym, name));
        g.slots += child.len();
        let ptr = NonNull::from(Box::leak(child));
        let idx = g.shapes.len();
        g.shapes.push(ShapePtr(ptr));
        g.trans.insert((parent.id, sym), idx);
        if runtime {
            g.runtime += 1;
        }
        // SAFETY: `ptr` was just created from a leaked Box owned by the table until drop.
        Trans::Child(unsafe { &*ptr.as_ptr() })
    }

    /// The shape for exactly this key sequence, or `None` if it has duplicates or is too big to
    /// share. Used by compiled object constructors with constant keys.
    pub fn shape_for_keys<'a>(&'a self, keys: &[&str]) -> Option<&'a Shape> {
        let mut cur: &'a Shape = &self.root;
        for k in keys {
            match self.shape_child(cur, k) {
                Trans::Child(s) => cur = s,
                _ => return None,
            }
        }
        Some(cur)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interner_roundtrip() {
        let i = Interner::new();
        let a = i.intern("a");
        let b = i.intern("b");
        assert_ne!(a, b);
        assert_eq!(i.intern("a"), a);
        assert_eq!(&*i.name(b).unwrap(), "b");
        assert_eq!(i.lookup("zzz"), None);
    }

    #[test]
    fn shapes_are_shared_and_ordered() {
        let e = EngineInner::new();
        let s1 = e.shape_for_keys(&["a", "b", "c"]).unwrap();
        let s2 = e.shape_for_keys(&["a", "b", "c"]).unwrap();
        let s3 = e.shape_for_keys(&["c", "b", "a"]).unwrap();
        assert!(std::ptr::eq(s1, s2));
        assert_ne!(s1.id(), s3.id());
        assert_eq!(s1.lookup(e.intern("b")), Some(1));
        assert_eq!(s3.lookup(e.intern("b")), Some(1));
        assert_eq!(s3.lookup(e.intern("a")), Some(2));
        assert_eq!(s1.lookup_name("c"), Some(2));
        assert!(e.shape_for_keys(&["a", "a"]).is_none());
    }

    #[test]
    fn big_shapes_use_sorted_tables() {
        let e = EngineInner::new();
        let keys: Vec<String> = (0..100).map(|i| format!("k{}", (i * 37) % 100)).collect();
        let refs: Vec<&str> = keys.iter().map(|s| s.as_str()).collect();
        let s = e.shape_for_keys(&refs).unwrap();
        for (i, k) in refs.iter().enumerate() {
            assert_eq!(s.lookup_name(k), Some(i));
            assert_eq!(s.lookup(e.intern(k)), Some(i));
        }
        assert_eq!(s.lookup_name("nope"), None);
        let too_many: Vec<String> = (0..MAX_SHAPE_KEYS + 1).map(|i| format!("x{i}")).collect();
        let refs: Vec<&str> = too_many.iter().map(|s| s.as_str()).collect();
        assert!(e.shape_for_keys(&refs).is_none());
    }

    #[test]
    fn interner_caps() {
        let i = Interner::new();
        assert!(i.intern_arc("abc", 10, 5).is_some());
        assert!(i.intern_arc("defg", 10, 5).is_none(), "3 + 4 bytes > 5");
        assert!(i.intern_arc("abc", 0, 0).is_some(), "known names are always found");
        assert_eq!(i.bytes(), 3);
        assert!(i.intern_arc("x", 1, 100).is_none(), "count cap");
        let e = EngineInner::new();
        let s = e.shape_for_keys(&["a"]).unwrap();
        assert_eq!(s.lookup(NO_SYMBOL), None);
        assert!(e.shape_for_keys(&[&"k".repeat(MAX_SHAPE_KEY_BYTES + 1)]).is_none());
    }

    #[test]
    fn transition_cache_serves_several_engines() {
        let engines: Vec<EngineInner> = (0..3).map(|_| EngineInner::new()).collect();
        for _ in 0..3 {
            for e in &engines {
                let s = e.shape_for_keys(&["p", "q"]).unwrap();
                assert_eq!(s.lookup_name("q"), Some(1));
                assert!(std::ptr::eq(s, e.shape_for_keys(&["p", "q"]).unwrap()));
            }
        }
        let n = TCACHE.with(|c| c.borrow().engines.len());
        assert!(n >= 3);
        let id = engines[0].id();
        drop(engines);
        TCACHE.with(|c| assert!(c.borrow().engines.iter().all(|t| t.engine_id != id)));
    }

    #[test]
    fn field_cache() {
        let c = FieldCache::new();
        assert_eq!(c.get(5), None);
        c.set(5, 3);
        assert_eq!(c.get(5), Some(3));
        assert_eq!(c.get(6), None);
        c.set(DICT_SHAPE_ID, 1);
        assert_eq!(c.get(DICT_SHAPE_ID), None);
    }
}
