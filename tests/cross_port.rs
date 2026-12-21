//! Cross-port check (SPEC section 7): the shared benchmark expression and input must produce
//! byte-identical JSON in jsonata2rust and in the JS reference (and the Java / JS ports, see
//! `scripts/cross_port_check.js`). The reference bytes are `benches/fixtures/expected/*.json`.
//!
//!   cargo test --features conformance-tests --test cross_port
#![cfg(feature = "conformance-tests")]

use jsonata2rust::{Engine, Scratch};
use std::path::PathBuf;

fn fx() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("benches").join("fixtures")
}

fn check(case_id: &str, expr_file: &str) {
    let expr = std::fs::read_to_string(fx().join(expr_file)).unwrap();
    let input = std::fs::read(fx().join("inputs").join("analytical.json")).unwrap();
    let expected = std::fs::read(fx().join("expected").join(format!("{}.json", case_id.replace('/', "__")))).unwrap();

    let engine = Engine::new();
    let compiled = engine.compile(&expr).expect("compile");
    let mut scratch = Scratch::new();

    // from a Document
    let doc = engine.parse_json(&input).expect("parse_json");
    let mut got = Vec::new();
    compiled.evaluate(&doc, &mut scratch).expect("evaluate").write_json(&mut got).expect("write_json");
    assert_eq!(String::from_utf8_lossy(&got), String::from_utf8_lossy(&expected), "{case_id}: Document input");

    // from a serde_json::Value (byte-identical too, because the output is built by the expression)
    let json: serde_json::Value = serde_json::from_slice(&input).unwrap();
    let mut got2 = Vec::new();
    compiled.evaluate_serde(&json, &mut scratch).expect("evaluate_serde").write_json(&mut got2).expect("write_json");
    assert_eq!(String::from_utf8_lossy(&got2), String::from_utf8_lossy(&expected), "{case_id}: serde_json input");
}

#[test]
fn analytical_fixture_is_byte_identical_to_reference() {
    check("family/analytical", "analytical.jsonata");
}
