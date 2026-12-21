//! Conformance tests.
//!
//! * Always: self-tests of the runner machinery (suite loading, deep equality, judging rules).
//! * `--features conformance-tests`: the official JSONata suite against jsonata2rust, every case, both input
//!   kinds (see `common/adapters/ours.rs`). A single failing case fails the test.
//!
//!   cargo test --features conformance-tests --test conformance --release
mod common;

use common::adapter::{Adapter, CaseOpts, Outcome};
use common::deq::deep_eq;
use common::report::Summary;
use common::runner::{judge, run_suite, Status};
use common::suite::Suite;
use serde_json::{json, Value};
use std::sync::Arc;

#[test]
fn vendored_suite_is_complete() {
    let s = Suite::load_default();
    assert_eq!(s.groups.len(), 102, "groups");
    assert_eq!(s.case_files, 1291, "case files");
    assert_eq!(s.datasets.len(), 28, "datasets");
    assert!(s.cases.len() >= 1291, "cases: {}", s.cases.len());
    // every case is well-formed: an expression, a resolvable dataset and an expectation
    for c in &s.cases {
        assert!(c.expr.is_ok(), "{}: {:?}", c.id, c.expr);
        assert!(c.data.is_ok(), "{}: {:?}", c.id, c.data);
        assert!(!matches!(c.expect, common::suite::Expect::Nothing), "{}", c.id);
    }
}

#[test]
fn deep_equality_follows_chai() {
    assert!(deep_eq(&json!({"a": 1, "b": [1, 2]}), &json!({"b": [1, 2], "a": 1.0})));
    assert!(!deep_eq(&json!([1, 2]), &json!([2, 1])));
    assert!(!deep_eq(&json!(0), &json!(false)));
    assert!(!deep_eq(&json!(null), &json!(0)));
    assert!(!deep_eq(&json!({"a": 1}), &json!({"a": 1, "b": 2})));
    assert!(deep_eq(&json!(1e7), &json!(10000000)));
}

/// Adapter that answers from a closure, to exercise the runner itself.
struct Mock(fn(&str) -> Outcome);
impl Adapter for Mock {
    fn name(&self) -> &'static str {
        "mock"
    }
    fn eval_case(&self, expr: &str, _d: Option<&Value>, _b: Option<&Value>, _o: &CaseOpts) -> Outcome {
        (self.0)(expr)
    }
}

#[test]
fn runner_isolates_panics_and_scores_cases() {
    let suite = Suite::load_default();
    let a: Arc<dyn Adapter> = Arc::new(Mock(|e| {
        if e.contains("$sum") {
            panic!("boom")
        }
        Outcome::Undefined
    }));
    let results = run_suite(&a, &suite, Some("function-sum/"));
    assert!(!results.is_empty());
    assert!(results.iter().any(|r| r.status == Status::Panic), "panic is caught per case");
    let summary = Summary::new("mock", results);
    assert_eq!(summary.passed() + summary.failed(), summary.total());
    assert!(summary.to_json()["failing_cases"].is_array());
}

#[test]
fn judge_rules() {
    let suite = Suite::load_default();
    let by = |id: &str| suite.cases.iter().find(|c| c.id == id).unwrap_or_else(|| panic!("no case {id}"));
    // function-assert/case000 expects error {code: D3141, message: "Too Expensive"}
    let c = by("function-assert/case000.json");
    let ok = Outcome::Error { code: Some("D3141".into()), token: None, message: Some("other".into()) };
    assert_eq!(judge(c, &ok, false).0, Status::Pass);
    assert_eq!(judge(c, &ok, true).0, Status::Fail, "message compared when exact");
    assert_eq!(judge(c, &Outcome::error("D3142"), false).0, Status::Fail);
    assert_eq!(judge(c, &Outcome::Result("1".into()), false).0, Status::Fail);
    // undefinedResult
    let u = by("blocks/case000.json");
    assert_eq!(judge(u, &Outcome::Undefined, false).0, Status::Pass);
    assert_eq!(judge(u, &Outcome::Result("null".into()), false).0, Status::Fail);
}

/// Without `--features conformance-tests` the official suite is not compiled in; say so instead of passing silently.
#[cfg(not(feature = "conformance-tests"))]
#[test]
fn official_suite_skipped_without_conformance_tests_feature() {
    eprintln!(
        "official JSONata suite SKIPPED: this build has no `conformance-tests` feature. Run \
         `cargo test --release --features conformance-tests --test conformance` to check conformance."
    );
}

#[cfg(feature = "conformance-tests")]
#[test]
fn official_suite_jsonata2rust() {
    let suite = Suite::load_default();
    let adapter = common::adapters::make("ours").unwrap();
    let results = run_suite(&adapter, &suite, std::env::var("J2R_FILTER").ok().as_deref());
    let summary = Summary::new("jsonata2rust", results);
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/conformance/ours.json");
    summary.write_json(&out).unwrap();
    println!("{}", summary.text_table(true));
    assert_eq!(
        summary.failed(),
        0,
        "{} of {} official cases fail (see {})",
        summary.failed(),
        summary.total(),
        out.display()
    );
}
