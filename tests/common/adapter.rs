//! The adapter interface: a JSONata implementation as seen by the conformance runner.
use serde_json::Value;

/// Per-case evaluation limits (`timelimit` ms and `depth`). In the JS runner they are applied
/// (via `timeboxExpression`) only when BOTH are present, so they are passed together or not at all.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CaseOpts {
    pub timelimit_ms: Option<u64>,
    pub depth: Option<u64>,
}

/// What evaluating one case did, from the point of view of the runner.
#[derive(Clone, Debug)]
pub enum Outcome {
    /// Evaluation produced a defined value, serialised as JSON text.
    Result(String),
    /// Evaluation produced `undefined` (no result).
    Undefined,
    /// Compilation or evaluation raised an error. `token` / `message` may be omitted by adapters
    /// that cannot report them; they are then not compared.
    Error { code: Option<String>, token: Option<String>, message: Option<String> },
    /// The implementation cannot evaluate this case (counts as a failure).
    Unsupported(String),
    /// The implementation panicked (filled in by the runner on `catch_unwind`).
    Panic(String),
}

impl Outcome {
    pub fn error(code: impl Into<String>) -> Outcome {
        Outcome::Error { code: Some(code.into()), token: None, message: None }
    }
}

/// Any JSONata implementation. Must be shareable across the per-case worker threads.
pub trait Adapter: Send + Sync + 'static {
    fn name(&self) -> &'static str;
    /// Whether the error `message` / `token` reported by this adapter are meant to match the
    /// reference text exactly (compared when the expectation has them). Third-party crates word
    /// their messages differently, so this is `false` for them; `true` for jsonata2rust.
    fn reports_exact_messages(&self) -> bool {
        false
    }
    /// Compile `expr` and evaluate it against `data` (`None` = undefined input) with the optional
    /// JSON object of `bindings`. Compile-time and run-time errors both come back as
    /// `Outcome::Error`.
    fn eval_case(&self, expr: &str, data: Option<&Value>, bindings: Option<&Value>, opts: &CaseOpts) -> Outcome;
}
