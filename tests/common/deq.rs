//! Deep equality mirroring chai's `deep.equal` on values produced by `JSON.parse`.
//!
//! * objects: same key set, key order irrelevant, values deep-equal;
//! * arrays: same length, element-wise deep-equal (order significant);
//! * numbers: compared as IEEE doubles (`1` equals `1.0` and `1e0`; JS has one number type);
//! * `null`, booleans, strings: strict equality (no coercion: `0 != false`, `"1" != 1`).
//!
//! chai also distinguishes `+0` from `-0`; no case in the vendored suite expects `-0`, and
//! serialisers differ on whether they print `-0`, so zero signs are deliberately NOT distinguished.
use serde_json::Value;

pub fn deep_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| deep_eq(p, q)),
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).map_or(false, |w| deep_eq(v, w)))
        }
        _ => false,
    }
}

/// Recursively sort object keys (for comparing serialisations whose key order is not defined).
pub fn normalise_keys(v: &Value) -> Value {
    match v {
        Value::Array(a) => Value::Array(a.iter().map(normalise_keys).collect()),
        Value::Object(o) => {
            let mut keys: Vec<&String> = o.keys().collect();
            keys.sort();
            let mut m = serde_json::Map::new();
            for k in keys {
                m.insert(k.clone(), normalise_keys(&o[k]));
            }
            Value::Object(m)
        }
        other => other.clone(),
    }
}
