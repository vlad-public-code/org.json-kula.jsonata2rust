//! The per-crate interface of the comparison harness (SPEC 8.1).
use crate::cases::Case;
use criterion::{measurement::WallTime, BenchmarkGroup};

#[derive(Clone, Debug, Default)]
pub struct Mem {
    /// Heap bytes still live after compiling the expression.
    pub compile_retained: i64,
    /// Heap bytes the ingested input form adds (None = the crate has no separate ingested form).
    pub input_retained: Option<i64>,
    /// Peak heap above the baseline during compile + ingest + one evaluation + serialisation.
    pub peak: i64,
}

pub trait Subject {
    fn name(&self) -> &'static str;
    /// One-line description of what each timed mode covers for this crate.
    fn notes(&self) -> &'static str;
    /// Compile, ingest and evaluate the case from the JSON bytes and return the result serialised
    /// as JSON text (`None` = undefined). `Err` = the crate cannot evaluate this case.
    /// Used for the same-answer assertion before anything is timed.
    fn answer(&self, case: &Case) -> Result<Option<String>, String>;
    /// Register the timed benchmarks for this case (compile once outside every timed region).
    fn bench(&self, g: &mut BenchmarkGroup<'_, WallTime>, case: &Case);
    fn memory(&self, case: &Case) -> Result<Mem, String>;
}
