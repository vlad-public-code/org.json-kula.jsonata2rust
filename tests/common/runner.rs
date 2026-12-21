//! Evaluates cases through an [`Adapter`] and judges the outcome like `run-test-suite.js`.
use super::adapter::{Adapter, CaseOpts, Outcome};
use super::deq::deep_eq;
use super::suite::{Case, Expect, Suite};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pass,
    /// Wrong result / wrong or missing error.
    Fail,
    Panic,
    Timeout,
    Unsupported,
    /// The whole process died (abort, stack overflow); only produced by the isolating driver.
    Crash,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CaseResult {
    pub id: String,
    pub group: String,
    pub status: Status,
    pub detail: String,
    pub micros: u64,
}

/// Default per-case wall-clock budget (override with `J2R_CASE_TIMEOUT_MS`).
pub fn default_timeout() -> Duration {
    let ms = std::env::var("J2R_CASE_TIMEOUT_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(10_000);
    Duration::from_millis(ms)
}

/// Silence the default panic message so caught panics do not flood the output.
pub fn quiet_panics() {
    std::panic::set_hook(Box::new(|_| {}));
}

/// Stack for the per-case worker thread (deep-recursion cases; reserved lazily by the OS).
const WORKER_STACK: usize = 256 * 1024 * 1024;

fn panic_message(p: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        s.to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "panic".to_string()
    }
}

/// Evaluate one case in a worker thread with panic isolation and a timeout.
/// `None` = the worker did not finish in time (the thread is leaked and keeps running).
pub fn evaluate_case(adapter: &Arc<dyn Adapter>, case: &Case, timeout: Duration) -> Option<Outcome> {
    let expr = match &case.expr {
        Ok(e) => e.clone(),
        Err(e) => return Some(Outcome::Unsupported(format!("harness: {e}"))),
    };
    let data = match &case.data {
        Ok(d) => d.clone(),
        Err(e) => return Some(Outcome::Unsupported(format!("harness: {e}"))),
    };
    let bindings = case.bindings.clone();
    // The JS runner applies the time/depth box only when both are present.
    let both = case.timelimit.is_some() && case.depth.is_some();
    let opts = CaseOpts {
        timelimit_ms: if both { case.timelimit } else { None },
        depth: if both { case.depth } else { None },
    };
    // JS: mocha timeout = 2 * timelimit. Allow a little slack for thread start-up.
    let budget = match case.timelimit {
        Some(t) => Duration::from_millis(t * 2 + 2000),
        None => timeout,
    };
    let (tx, rx) = mpsc::channel();
    let adapter = adapter.clone();
    let spawned = std::thread::Builder::new().stack_size(WORKER_STACK).spawn(move || {
        let out =
            catch_unwind(AssertUnwindSafe(|| adapter.eval_case(&expr, data.as_deref(), bindings.as_ref(), &opts)))
                .unwrap_or_else(|p| Outcome::Panic(panic_message(p)));
        let _ = tx.send(out);
    });
    if let Err(e) = spawned {
        return Some(Outcome::Unsupported(format!("cannot spawn worker thread: {e}")));
    }
    rx.recv_timeout(budget).ok()
}

fn contained_error(
    expected: &serde_json::Map<String, Value>,
    code: &Option<String>,
    token: &Option<String>,
    message: &Option<String>,
    exact: bool,
) -> Result<(), String> {
    if lenient_codes() {
        return Ok(());
    }
    for (k, v) in expected {
        match k.as_str() {
            "code" => {
                if code.as_deref() != v.as_str() {
                    return Err(format!("error code: expected {v}, got {code:?}"));
                }
            }
            "token" => {
                if let (true, Some(t)) = (exact, token) {
                    if Some(t.as_str()) != v.as_str() {
                        return Err(format!("error token: expected {v}, got {t:?}"));
                    }
                }
            }
            "message" => {
                if let (true, Some(m)) = (exact, message) {
                    if Some(m.as_str()) != v.as_str() {
                        return Err(format!("error message: expected {v}, got {m:?}"));
                    }
                }
            }
            // `function`, `category`, `value`, ...: structured fields no adapter reports; not compared.
            _ => {}
        }
    }
    Ok(())
}

fn clip(s: &str) -> String {
    if s.chars().count() > 200 {
        format!("{}...", s.chars().take(200).collect::<String>())
    } else {
        s.to_string()
    }
}

/// `J2R_LENIENT_CODES=1`: context-only mode in which an expected error is satisfied by ANY raised
/// error (the code is not compared). Used to show how much of a crate's score is about error codes.
fn lenient_codes() -> bool {
    std::env::var("J2R_LENIENT_CODES").map_or(false, |v| v == "1")
}

/// Decide pass/fail exactly as the JS runner would for this outcome.
pub fn judge(case: &Case, outcome: &Outcome, exact: bool) -> (Status, String) {
    use Status::*;
    match outcome {
        Outcome::Panic(m) => return (Panic, m.clone()),
        Outcome::Unsupported(m) => return (Unsupported, m.clone()),
        _ => {}
    }
    let fail = |m: String| (Fail, m);
    match (&case.expect, outcome) {
        (Expect::Nothing, _) => fail("Nothing to test in this test case".into()),
        // --- error outcomes
        (Expect::Undefined | Expect::Result(_), Outcome::Error { code, message, .. }) => {
            fail(format!("unexpected exception {code:?}: {message:?}"))
        }
        (Expect::ErrorObject(exp), Outcome::Error { code, token, message }) => {
            match contained_error(exp, code, token, message, exact) {
                Ok(()) => (Pass, String::new()),
                Err(e) => fail(e),
            }
        }
        (Expect::Code { code: ec, token: et }, Outcome::Error { code, token, .. }) => {
            if !lenient_codes() && code.as_deref() != Some(ec.as_str()) {
                return fail(format!("error code: expected {ec}, got {code:?}"));
            }
            if let (true, Some(et), Some(t)) = (exact, et, token) {
                if et != t {
                    return fail(format!("error token: expected {et}, got {t}"));
                }
            }
            (Pass, String::new())
        }
        // --- non-error outcomes
        (Expect::Undefined, Outcome::Undefined) => (Pass, String::new()),
        (Expect::Undefined, Outcome::Result(t)) => fail(format!("expected undefined, got {}", clip(t))),
        (Expect::Result(exp), Outcome::Result(t)) => match serde_json::from_str::<Value>(t) {
            Ok(got) if deep_eq(&got, exp) => (Pass, String::new()),
            Ok(got) => fail(format!("expected {}, got {}", clip(&exp.to_string()), clip(&got.to_string()))),
            Err(e) => fail(format!("result is not valid JSON ({e}): {}", clip(t))),
        },
        (Expect::Result(exp), Outcome::Undefined) => {
            fail(format!("expected {}, got undefined", clip(&exp.to_string())))
        }
        (Expect::ErrorObject(_) | Expect::Code { .. }, Outcome::Result(t)) => {
            fail(format!("expected an error, got result {}", clip(t)))
        }
        (Expect::ErrorObject(_) | Expect::Code { .. }, Outcome::Undefined) => {
            fail("expected an error, got undefined".into())
        }
        (_, Outcome::Panic(_) | Outcome::Unsupported(_)) => unreachable!(),
    }
}

/// Run one case end to end. A timeout leaves its worker thread running; see `isolate` for the
/// process-level answer to that.
pub fn run_case(adapter: &Arc<dyn Adapter>, case: &Case, timeout: Duration) -> CaseResult {
    let t0 = Instant::now();
    let (status, detail) = match evaluate_case(adapter, case, timeout) {
        None => (Status::Timeout, "case exceeded its time budget".to_string()),
        Some(out) => judge(case, &out, adapter.reports_exact_messages()),
    };
    CaseResult {
        id: case.id.clone(),
        group: case.group.clone(),
        status,
        detail,
        micros: t0.elapsed().as_micros() as u64,
    }
}

/// Run every case (optionally restricted by an id substring filter) in-process.
pub fn run_suite(adapter: &Arc<dyn Adapter>, suite: &Suite, filter: Option<&str>) -> Vec<CaseResult> {
    quiet_panics();
    let timeout = default_timeout();
    suite
        .cases
        .iter()
        .filter(|c| filter.map_or(true, |f| c.id.contains(f)))
        .map(|c| run_case(adapter, c, timeout))
        .collect()
}
