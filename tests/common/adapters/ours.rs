//! Adapter for jsonata2rust itself (feature `conformance-tests`). Written against the SPEC section 4 API; if
//! the final signatures differ, this file and `benches/comparison/ours.rs` are the only places to
//! adjust.
//!
//! Every case is evaluated twice, once from a `Document` (bytes ingested into the arena
//! representation) and once in place from a `serde_json::Value` (SPEC D17). The two serialised
//! results must be identical after key-order normalisation (SPEC section 7, input-kind parity);
//!
//! API assumptions beyond SPEC section 4 (adjust when the real API lands): `Bindings::set(&str, &serde_json::Value)`;
//! evaluation with an *undefined* input (suite `dataset: null`) via `evaluate_with_opt` /
//! `evaluate_serde_with_opt` taking `Option<&Document>` / `Option<&serde_json::Value>` and returning
//! `Option<Value>` (None = undefined result); `Engine::new()` is rebuilt per case (cheap, isolates state).
//! A mismatch is reported as an `Outcome::Panic("input-kind parity: ...")`, i.e. a failure.
use crate::common::adapter::{Adapter, CaseOpts, Outcome};
use crate::common::deq::normalise_keys;
use jsonata2rust::{Engine, Scratch};
use serde_json::Value as Json;

pub struct Ours;

impl Ours {
    pub fn new() -> Ours {
        Ours
    }
}

/// `J2R_CRANELIFT` switches the Cranelift option on only when it is `1` or `true` (any case);
/// unset, empty, `0`, `false` or anything else leave it off.
fn cranelift_requested(v: Option<&str>) -> bool {
    matches!(v.map(str::trim), Some(s) if s == "1" || s.eq_ignore_ascii_case("true"))
}

#[test]
fn cranelift_env_values() {
    for on in ["1", "true", "TRUE", " 1 "] {
        assert!(cranelift_requested(Some(on)), "{on:?}");
    }
    for off in ["", "0", "false", "no", "2"] {
        assert!(!cranelift_requested(Some(off)), "{off:?}");
    }
    assert!(!cranelift_requested(None));
}

fn error_outcome(e: &jsonata2rust::error::JsonataError) -> Outcome {
    Outcome::Error { code: Some(e.code.clone()), token: e.token.clone(), message: Some(e.message.clone()) }
}

impl Adapter for Ours {
    fn name(&self) -> &'static str {
        "jsonata2rust"
    }
    fn reports_exact_messages(&self) -> bool {
        true
    }

    fn eval_case(&self, expr: &str, data: Option<&Json>, bindings: Option<&Json>, opts: &CaseOpts) -> Outcome {
        let engine = Engine::new();
        // SPEC D14 optional limits: the reference runner applies them only when both are present
        let limits = match (opts.timelimit_ms, opts.depth) {
            (Some(t), Some(d)) => {
                jsonata2rust::Limits::new().with_max_depth(d as u32).with_timeout_ms(t).with_u1001(true)
            }
            _ => jsonata2rust::Limits::default(),
        };
        let expression = match engine.compile_with(
            expr,
            jsonata2rust::CompileOptions::default()
                .with_limits(limits)
                .with_cranelift(cranelift_requested(std::env::var("J2R_CRANELIFT").ok().as_deref())),
        ) {
            Ok(e) => e,
            Err(e) => return error_outcome(&e),
        };
        let mut scratch = Scratch::new();

        let mut bound = expression.bindings();
        if let Some(Json::Object(b)) = bindings {
            for (k, v) in b {
                if let Err(e) = bound.set(k, v) {
                    return error_outcome(&e);
                }
            }
        }

        // 1) from a Document
        let doc_text = data.map(|d| d.to_string());
        let from_doc: Result<Option<String>, Outcome> = (|| {
            let doc = match &doc_text {
                Some(t) => Some(engine.parse_json(t.as_bytes()).map_err(|e| error_outcome(&e))?),
                None => None,
            };
            let out =
                expression.evaluate_with_opt(doc.as_ref(), &bound, &mut scratch).map_err(|e| error_outcome(&e))?;
            Ok(out.map(|v| {
                let mut buf = Vec::new();
                v.write_json(&mut buf).expect("write_json");
                String::from_utf8(buf).expect("utf8")
            }))
        })();

        // 2) from a serde_json::Value, no ingest
        let from_serde: Result<Option<String>, Outcome> = (|| {
            let out = expression.evaluate_serde_with_opt(data, &bound, &mut scratch).map_err(|e| error_outcome(&e))?;
            Ok(out.map(|v| {
                let mut buf = Vec::new();
                v.write_json(&mut buf).expect("write_json");
                String::from_utf8(buf).expect("utf8")
            }))
        })();

        match (from_doc, from_serde) {
            (Ok(a), Ok(b)) => {
                let na = a.as_deref().map(|s| normalise_keys(&serde_json::from_str(s).unwrap()));
                let nb = b.as_deref().map(|s| normalise_keys(&serde_json::from_str(s).unwrap()));
                if na != nb {
                    return Outcome::Panic(format!(
                        "input-kind parity: Document gave {a:?}, serde_json::Value gave {b:?}"
                    ));
                }
                match a {
                    Some(s) => Outcome::Result(s),
                    None => Outcome::Undefined,
                }
            }
            (Err(Outcome::Error { code: c1, .. }), Err(Outcome::Error { code: c2, .. })) if c1 != c2 => {
                Outcome::Panic(format!("input-kind parity: error codes differ {c1:?} vs {c2:?}"))
            }
            (Err(a), Err(_)) => a,
            (a, b) => Outcome::Panic(format!("input-kind parity: Document {a:?} vs serde {b:?}")),
        }
    }
}
