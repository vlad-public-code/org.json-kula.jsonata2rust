//! Memory layout of the runtime structures that generated code reads directly.
//!
//! `Value` is `repr(u8)` and `ArrayData` / `ObjectData` are `repr(C)`, which fixes the tag byte and
//! the field order; the remaining unknowns (the layout of the `&[Value]` fat pointer, the offset
//! of the id inside `Shape`) are measured here and cross-checked against real instances by
//! [`probe`]. If anything disagrees the JIT stays off and every site uses the closures.
//!
//! Invariants the generated code relies on besides the offsets:
//! * every tag past [`TAG_OBJECT`] (functions, regexes, foreign `serde_json` nodes) is opaque: the
//!   kernels deopt on it and never read its payload;
//! * an object in dictionary mode (`ObjectData::dict` is `Some`) always carries the dictionary
//!   pseudo-shape (`DICT_SHAPE_ID`), which no inline cache ever stores, so the inline slot read
//!   can only hit shared-shape objects (checked by a `debug_assert` in `jit::field_slow`);
//! * string constants are compared as native-order words, so byte order does not matter; still,
//!   [`probe`] enables only little-endian x86-64 and AArch64 (the tested hosts, where the
//!   unaligned 8-byte string loads are cheap and never trap).

use crate::runtime::shape::{EngineInner, Shape};
use crate::runtime::value::{tag, ArrayData, ObjectData, Value};

/// Tag bytes: the explicit discriminants of `Value` (`runtime::value::tag`).
pub const TAG_UNDEFINED: i64 = tag::UNDEFINED as i64;
pub const TAG_NULL: i64 = tag::NULL as i64;
pub const TAG_BOOL: i64 = tag::BOOL as i64;
pub const TAG_NUMBER: i64 = tag::NUMBER as i64;
pub const TAG_STRING: i64 = tag::STRING as i64;
pub const TAG_ARRAY: i64 = tag::ARRAY as i64;
pub const TAG_OBJECT: i64 = tag::OBJECT as i64;
// every tag past `TAG_OBJECT` is opaque to the kernels (see the module docs)
const _: () = assert!(
    (tag::FUNCTION as i64) > TAG_OBJECT
        && (tag::REGEX as i64) > TAG_OBJECT
        && (tag::FOREIGN_OBJECT as i64) > TAG_OBJECT
        && (tag::FOREIGN_ARRAY as i64) > TAG_OBJECT
);

/// Size of a `Value` in bytes (the stride of every item slice).
pub const VALUE_SIZE: i32 = 16;
/// Payload offset inside a `Value` (pointer, `f64`); a `Bool` payload sits at offset 1.
pub const PAYLOAD: i32 = 8;
pub const BOOL_PAYLOAD: i32 = 1;

/// `ArrayData`: flags byte, then the `&[Value]` fat pointer.
pub const ARRAY_FLAGS: i32 = 0;
pub const ARRAY_ITEMS_PTR: i32 = 8;
pub const ARRAY_ITEMS_LEN: i32 = 16;

/// `ObjectData`: shape pointer, then the `&[Value]` fat pointer of the slots.
pub const OBJ_SHAPE: i32 = 0;
pub const OBJ_VALUES_PTR: i32 = 8;
pub const OBJ_VALUES_LEN: i32 = 16;

/// `StrBox`: the `&str` it holds (pointer, length).
pub const STR_PTR: i32 = 0;
pub const STR_LEN: i32 = 8;

/// Offset of the id inside a `Shape`.
pub fn shape_id_offset() -> i32 {
    Shape::ID_OFFSET as i32
}

fn tag_of(v: Value<'_>) -> u8 {
    // SAFETY: `Value` is `repr(u8)`, so its first byte is the tag.
    unsafe { *(&v as *const Value<'_> as *const u8) }
}

fn word(p: *const u8, off: i32) -> usize {
    // SAFETY: only called on live structures at offsets inside them.
    unsafe { std::ptr::read_unaligned(p.add(off as usize) as *const usize) }
}

/// Check every assumption above against real values. `true` = generated code may read the structures.
pub fn probe() -> bool {
    // the tested hosts; unaligned 8-byte loads are cheap there
    if !cfg!(any(target_arch = "x86_64", target_arch = "aarch64")) || cfg!(target_endian = "big") {
        return false;
    }
    if std::mem::size_of::<Value<'_>>() != VALUE_SIZE as usize || std::mem::align_of::<Value<'_>>() != 8 {
        return false;
    }
    // tags
    let arr = ArrayData { flags: 0, items: &[] };
    let eng = EngineInner::new();
    let shape = eng.root_shape();
    let obj = ObjectData { shape, values: &[], dict: None };
    let sb0 = crate::runtime::value::StrBox::new("s");
    let tags_ok = tag_of(Value::Undefined) == TAG_UNDEFINED as u8
        && tag_of(Value::Null) == TAG_NULL as u8
        && tag_of(Value::Bool(true)) == TAG_BOOL as u8
        && tag_of(Value::Number(1.0)) == TAG_NUMBER as u8
        && tag_of(Value::String(&sb0)) == TAG_STRING as u8
        && tag_of(Value::Array(&arr)) == TAG_ARRAY as u8
        && tag_of(Value::Object(&obj)) == TAG_OBJECT as u8;
    if !tags_ok {
        return false;
    }
    // foreign nodes must sort after the native containers (the kernels deopt on `tag > TAG_OBJECT`)
    #[cfg(feature = "serde_json")]
    {
        let (m, v) = (serde_json::Map::new(), Vec::new());
        if tag_of(Value::ForeignObject(&m)) as i64 <= TAG_OBJECT || tag_of(Value::ForeignArray(&v)) as i64 <= TAG_OBJECT
        {
            return false;
        }
    }
    // payloads
    let n = Value::Number(1.5);
    let np = &n as *const Value<'_> as *const u8;
    if word(np, PAYLOAD) as u64 != 1.5f64.to_bits() {
        return false;
    }
    let b = Value::Bool(true);
    // SAFETY: reading the bool byte of a live `Value::Bool`.
    if unsafe { *(&b as *const Value<'_> as *const u8).add(BOOL_PAYLOAD as usize) } != 1 {
        return false;
    }
    let ap = Value::Array(&arr);
    if word(&ap as *const Value<'_> as *const u8, PAYLOAD) != &arr as *const ArrayData<'_> as usize {
        return false;
    }
    // array header
    let items = [Value::Null, Value::Number(2.0), Value::Bool(false)];
    let arr = ArrayData { flags: 0x15, items: &items };
    let ap = &arr as *const ArrayData<'_> as *const u8;
    // SAFETY: reading the flags byte of a live `ArrayData`.
    if unsafe { *ap.add(ARRAY_FLAGS as usize) } != 0x15
        || word(ap, ARRAY_ITEMS_PTR) != items.as_ptr() as usize
        || word(ap, ARRAY_ITEMS_LEN) != items.len()
    {
        return false;
    }
    // object header
    let vals = [Value::Number(7.0), Value::Null];
    let obj = ObjectData { shape, values: &vals, dict: None };
    let op = &obj as *const ObjectData<'_> as *const u8;
    if word(op, OBJ_SHAPE) != shape as *const Shape as usize
        || word(op, OBJ_VALUES_PTR) != vals.as_ptr() as usize
        || word(op, OBJ_VALUES_LEN) != vals.len()
    {
        return false;
    }
    // string header
    let text = "héllo";
    let sb = crate::runtime::value::StrBox::new(text);
    let sbp = &sb as *const crate::runtime::value::StrBox<'_> as *const u8;
    if word(sbp, STR_PTR) != text.as_ptr() as usize || word(sbp, STR_LEN) != text.len() {
        return false;
    }
    // shape id
    let sp = shape as *const Shape as *const u8;
    // SAFETY: reading the `u32` id of a live `Shape`.
    let id = unsafe { std::ptr::read_unaligned(sp.add(shape_id_offset() as usize) as *const u32) };
    id == shape.id()
}

#[cfg(test)]
mod tests {
    #[test]
    fn layout_matches() {
        assert!(super::probe());
    }
    #[test]
    fn result_size_unchanged() {
        // `repr(u8)` must not make the closure return type larger
        assert_eq!(std::mem::size_of::<crate::error::Result<crate::runtime::value::Value<'static>>>(), 16);
    }
}
