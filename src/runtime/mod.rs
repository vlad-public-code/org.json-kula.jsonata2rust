//! Value layer: value model, arena, interner/shapes, JSON ingest and serialisation.
pub mod arena;
pub(crate) mod budget;
pub(crate) mod builtins;
pub mod ctx;
pub mod document;
pub mod json;
pub(crate) mod lambda;
pub mod number;
pub(crate) mod path;
pub mod shape;
pub mod stack;
pub mod value;

#[cfg(test)]
mod tests;

pub use arena::Arena;
pub use ctx::Ctx;
pub use document::Document;
pub use json::JsonOptions;
pub use shape::{FieldCache, Shape, Symbol};
pub use value::{flags, ArrayData, FuncData, LambdaData, NativeFn, ObjectData, RegexData, StrBox, Value};

use crate::error::JsonataError;

/// Build a boxed error with just a code and message (position unknown).
pub fn err(code: &str, message: &str) -> Box<JsonataError> {
    Box::new(JsonataError {
        code: code.to_string(),
        position: 0,
        token: None,
        value: None,
        message: message.to_string(),
    })
}
