//! Built-in function library. Each submodule exports `register(&mut Vec<&'static NativeFn>)`.
pub mod collections;
pub mod numeric; // numeric, aggregates, boolean-cast, datetime
pub mod string; // string, regex, codec functions // arrays, objects, higher-order, $error/$assert/$type etc.
pub fn all() -> Vec<&'static crate::runtime::value::NativeFn> {
    let mut t = Vec::new();
    string::register(&mut t);
    numeric::register(&mut t);
    collections::register(&mut t);
    t
}
