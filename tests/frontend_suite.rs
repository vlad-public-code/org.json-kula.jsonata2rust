//! Front-end conformance: every case of the official JSONata test suite must parse, and the
//! cases that expect a parse-time error (`S01xx`..`S04xx`) must fail with exactly that code
//! (and token, when the case names one).
//!
//! Suite location: `$JSONATA_TEST_SUITE`, else `tests/test-suite` of this crate (vendored).
use jsonata2rust::__private::parse;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

fn suite_dir() -> PathBuf {
    if let Ok(p) = std::env::var("JSONATA_TEST_SUITE") {
        return PathBuf::from(p);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("test-suite")
}

struct Case {
    id: String,
    expr: String,
    code: Option<String>,
    token: Option<String>,
}

fn load_cases() -> Vec<Case> {
    let groups = suite_dir().join("groups");
    let mut cases = Vec::new();
    let mut dirs: Vec<_> = fs::read_dir(&groups).expect("suite groups dir").map(|e| e.unwrap().path()).collect();
    dirs.sort();
    for dir in dirs.into_iter().filter(|p| p.is_dir()) {
        let mut files: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).collect();
        files.sort();
        for file in files.into_iter().filter(|p| p.extension().is_some_and(|e| e == "json")) {
            let text = fs::read_to_string(&file).unwrap();
            let v: Value = serde_json::from_str(&escape_lone_surrogates(&text))
                .unwrap_or_else(|e| panic!("{}: {}", file.display(), e));
            let items: Vec<Value> = match v {
                Value::Array(a) => a,
                other => vec![other],
            };
            for (i, item) in items.iter().enumerate() {
                let expr = if let Some(f) = item.get("expr-file").and_then(|v| v.as_str()) {
                    fs::read_to_string(dir.join(f)).unwrap()
                } else {
                    item.get("expr").and_then(|v| v.as_str()).expect("case without expr").to_string()
                };
                let (code, token) = match item.get("error") {
                    Some(e) if e.is_object() => (
                        e.get("code").and_then(|v| v.as_str()).map(String::from),
                        e.get("token").and_then(|v| v.as_str()).map(String::from),
                    ),
                    _ => (
                        item.get("code").and_then(|v| v.as_str()).map(String::from),
                        item.get("token").and_then(|v| v.as_str()).map(String::from),
                    ),
                };
                cases.push(Case {
                    id: format!(
                        "{}/{}#{}",
                        dir.file_name().unwrap().to_string_lossy(),
                        file.file_name().unwrap().to_string_lossy(),
                        i
                    ),
                    expr,
                    code,
                    token,
                });
            }
        }
    }
    cases
}

#[test]
fn official_suite_front_end() {
    let cases = load_cases();
    assert!(cases.len() > 1000, "suite not found or too small: {} cases", cases.len());
    let (mut ok_parse, mut ok_err, mut failures) = (0usize, 0usize, Vec::new());
    for c in &cases {
        let result = parse(&c.expr);
        match c.code.as_deref() {
            Some(code) if code.starts_with('S') => match result {
                Ok(_) => failures.push(format!("{}: expected {} but parsed OK: {:?}", c.id, code, c.expr)),
                Err(e) => {
                    if e.code != code {
                        failures.push(format!(
                            "{}: expected {} got {} ({}) for {:?}",
                            c.id, code, e.code, e.message, c.expr
                        ));
                    } else if c.token.is_some() && e.token != c.token {
                        failures.push(format!("{}: {} token {:?} != expected {:?}", c.id, code, e.token, c.token));
                    } else {
                        ok_err += 1;
                    }
                }
            },
            _ => match result {
                Ok(ast) => {
                    ok_parse += 1;
                    // the optimizer must accept every parsed tree and be idempotent
                    let once = ast.optimize();
                    let twice = once.clone().optimize();
                    if once != twice {
                        failures.push(format!("{}: optimizer not idempotent for {:?}", c.id, c.expr));
                    }
                }
                Err(e) => {
                    failures.push(format!("{}: parse failed with {} ({}) for {:?}", c.id, e.code, e.message, c.expr))
                }
            },
        }
    }
    eprintln!(
        "front-end suite: {} cases, {} parsed OK, {} expected parse errors matched, {} failures",
        cases.len(),
        ok_parse,
        ok_err,
        failures.len()
    );
    assert!(failures.is_empty(), "{} failures:\n{}", failures.len(), failures.join("\n"));
}

/// serde_json cannot represent lone UTF-16 surrogates (`"\uD800"`). Such an escape is rewritten
/// to `\uD800` so the JSONata expression text still contains the escape, which the JSONata
/// string-literal lexer decodes itself. Valid high+low pairs are left alone.
fn escape_lone_surrogates(text: &str) -> String {
    const BS: char = '\u{5c}';
    let b: Vec<char> = text.chars().collect();
    let hex4 = |i: usize| -> Option<u32> {
        if i + 6 <= b.len() && b[i] == BS && b[i + 1] == 'u' {
            let s: String = b[i + 2..i + 6].iter().collect();
            u32::from_str_radix(&s, 16).ok()
        } else {
            None
        }
    };
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == BS && i + 1 < b.len() && b[i + 1] != 'u' {
            out.push(b[i]);
            out.push(b[i + 1]);
            i += 2;
            continue;
        }
        if let Some(c) = hex4(i) {
            if (0xD800..0xDC00).contains(&c) && hex4(i + 6).is_some_and(|l| (0xDC00..0xE000).contains(&l)) {
                out.extend(&b[i..i + 12]);
                i += 12;
                continue;
            }
            if (0xD800..0xE000).contains(&c) {
                out.push(BS);
                out.extend(&b[i..i + 6]);
                i += 6;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// Differential test against the reference parser: `tests/frontend_golden.jsonl` holds, for every
/// suite expression plus extra edge cases, the S-expression of the AST produced by jsonata's own
/// `parser.js` (or the error it throws). Regenerate with `node tests/tools/ast_dump.js`.
#[test]
fn matches_reference_parser() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("frontend_golden.jsonl");
    let text = fs::read_to_string(&path).expect("tests/frontend_golden.jsonl");
    let (mut total, mut skipped, mut failures) = (0usize, 0usize, Vec::new());
    for line in text.lines().filter(|l| !l.is_empty()) {
        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => {
                skipped += 1; // expression contains a lone surrogate, not representable
                continue;
            }
        };
        total += 1;
        let expr = v["expr"].as_str().unwrap();
        match parse(expr) {
            Ok(ast) => match v.get("sexpr").and_then(|s| s.as_str()) {
                Some(want) => {
                    let got = strip_seeking(&ast.to_sexpr());
                    let want = strip_seeking(want);
                    if got != want {
                        failures.push(format!("AST differs for {:?}\n  want {}\n  got  {}", expr, want, got));
                    }
                }
                None => failures.push(format!("{:?}: reference failed with {}, we parsed", expr, v["error"])),
            },
            Err(e) => match v.get("error") {
                Some(w) => {
                    let code = w["code"].as_str().unwrap_or("");
                    let pos = w["position"].as_u64();
                    let tok = w["token"].as_str();
                    if e.code != code
                        || pos.is_some_and(|p| p as usize != e.position)
                        || (tok.is_some() && e.token.as_deref() != tok)
                    {
                        failures.push(format!(
                            "{:?}: reference error {} but got {} pos {} token {:?}",
                            expr, w, e.code, e.position, e.token
                        ));
                    }
                }
                None => failures.push(format!("{:?}: we failed with {} but reference parsed", expr, e.code)),
            },
        }
    }
    eprintln!(
        "reference differential: {} expressions compared, {} skipped, {} mismatches",
        total,
        skipped,
        failures.len()
    );
    assert!(total > 1000);
    assert!(
        failures.is_empty(),
        "{} mismatches:\n{}",
        failures.len(),
        failures.iter().take(40).cloned().collect::<Vec<_>>().join("\n")
    );
}

/// The reference shares one array between a node and its parent for `seekingParent` (so child
/// lists grow when a parent merges more slots in); we keep per-node lists. The lists are not used
/// after parsing, so they are removed from both sides before comparing.
fn strip_seeking(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(" :seeking-parent [") {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let end = tail.find(']').unwrap();
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Robustness: no suite expression, nor any of its prefixes, may make the parser panic.
#[test]
fn truncated_expressions_never_panic() {
    let mut n = 0usize;
    for c in load_cases() {
        let ends: Vec<usize> = c.expr.char_indices().map(|(i, _)| i).collect();
        for &end in ends.iter().step_by(3) {
            let _ = parse(&c.expr[..end]);
            n += 1;
        }
    }
    assert!(n > 1000);
}
