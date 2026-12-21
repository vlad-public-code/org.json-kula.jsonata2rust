//! Hooks for this crate's own tests and tools. Hidden, not part of the supported API, no
//! stability promise.
//!
//! Everything here is safe by construction: only owned data (syntax trees, text) goes in or out.
//! The compiler's modules themselves (`parser`, `compile`, `runtime::lambda`, ...) are
//! crate-private, because their items hand out values that borrow storage the caller could drop.
//! These must not compile:
//!
//! ```compile_fail,E0603
//! let _ = jsonata2rust::compile::eval::compile_program;
//! ```
//! ```compile_fail,E0603
//! let _ = jsonata2rust::runtime::lambda::Frame::new;
//! ```
//! ```compile_fail,E0603
//! let _ = jsonata2rust::parser::parse("1");
//! ```
//! ```compile_fail,E0603
//! let _ = jsonata2rust::api::EngineInner::new();
//! ```

use std::any::Any;
use std::sync::{Arc, Weak};

use crate::error::Result;

/// A parsed expression (owned syntax tree).
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedExpr(crate::ast::Ast);

impl ParsedExpr {
    /// The tree in the s-expression form the front-end tests compare against the reference.
    pub fn to_sexpr(&self) -> String {
        self.0.to_sexpr()
    }
    /// The tree after the optimizer.
    pub fn optimize(self) -> ParsedExpr {
        ParsedExpr(crate::optimizer::optimize(self.0))
    }
}

/// Parse an expression (syntax errors only; nothing is compiled).
pub fn parse(src: &str) -> Result<ParsedExpr> {
    crate::parser::parse(src).map(ParsedExpr)
}

/// A weak handle on the engine's shared storage, to check that nothing keeps it alive.
pub fn engine_liveness(e: &crate::Engine) -> Weak<dyn Any + Send + Sync> {
    let a: Arc<dyn Any + Send + Sync> = e.inner().clone();
    Arc::downgrade(&a)
}
