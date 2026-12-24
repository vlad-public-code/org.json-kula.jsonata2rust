//! Owned results: `Expression::evaluate_owned` and `Expression::evaluate_serde_owned` return a
//! `serde_json::Value` that borrows neither the expression, the input nor the scratch (`None` for
//! JSONata `undefined`), converted exactly like `Value::to_serde`.
#![cfg(feature = "serde_json")]
use jsonata2rust::{CompileOptions, Document, Engine, Limits, Scratch};
use serde_json::{json, Value as J};

const DOC: &str = r#"{"a":[1,2,3],"s":"txt","o":{"x":1.5,"y":[true,null,{"z":"w"}]},"items":[{"k":"p","v":2},{"k":"q","v":3},{"k":"p","v":4}]}"#;

/// Both owned methods on both input kinds; asserts they agree and returns the result.
fn owned(e: &Engine, expr: &str, input: &str) -> Option<J> {
    let ex = e.compile(expr).unwrap();
    let doc = e.parse_json(input).unwrap();
    let json: J = serde_json::from_str(input).unwrap();
    let mut sc = Scratch::new();
    let a = ex.evaluate_owned(&doc, &mut sc).unwrap();
    let b = ex.evaluate_serde_owned(&json, &mut sc).unwrap();
    assert_eq!(a, b, "{expr}: document and serde input differ");
    a
}

#[test]
fn scalars() {
    let e = Engine::new();
    assert_eq!(owned(&e, "1 + 2", "{}"), Some(json!(3)));
    assert_eq!(owned(&e, "1.5 * 3", "{}"), Some(json!(4.5)));
    assert_eq!(owned(&e, "-0", "{}"), Some(json!(0)));
    assert_eq!(owned(&e, "true and false", "{}"), Some(json!(false)));
    assert_eq!(owned(&e, "null", "{}"), Some(J::Null));
    assert_eq!(owned(&e, "s", DOC), Some(json!("txt")));
}

/// A string literal is a constant of the expression: `evaluate` returns it without a copy, the
/// owned result copies it out.
#[test]
fn string_literals_are_copied_out() {
    let e = Engine::new();
    assert_eq!(owned(&e, r#""abc""#, "{}"), Some(json!("abc")));
    assert_eq!(owned(&e, r#""a" & "b""#, "{}"), Some(json!("ab")));
    assert_eq!(owned(&e, r#"["abc", "abc"]"#, "{}"), Some(json!(["abc", "abc"])));
}

#[test]
fn containers() {
    let e = Engine::new();
    assert_eq!(owned(&e, "a", DOC), Some(json!([1, 2, 3])));
    assert_eq!(owned(&e, "a[1]", DOC), Some(json!(2)));
    assert_eq!(owned(&e, "o", DOC), Some(json!({"x": 1.5, "y": [true, null, {"z": "w"}]})));
    assert_eq!(owned(&e, "items{k: $sum(v)}", DOC), Some(json!({"p": 6, "q": 3})));
    assert_eq!(
        owned(&e, "{'n': $count(a), 'nested': [a, {'deep': [[o.y[2]]]}]}", DOC),
        // (array constructors flatten their array members, as in JSONata)
        Some(json!({"n": 3, "nested": [1, 2, 3, {"deep": [[{"z": "w"}]]}]}))
    );
    assert_eq!(owned(&e, "[]", "{}"), Some(json!([])));
    assert_eq!(owned(&e, "{}", "{}"), Some(json!({})));
}

#[test]
fn undefined_is_none() {
    let e = Engine::new();
    assert_eq!(owned(&e, "missing", DOC), None);
    assert_eq!(owned(&e, "a[10]", DOC), None);
    assert_eq!(owned(&e, "items[v > 100].k", DOC), None);
    // undefined members are left out, as in `to_serde`
    assert_eq!(owned(&e, "{'a': missing, 'b': 1}", DOC), Some(json!({"b": 1})));
}

/// Function and regex values convert as in `to_serde` (an empty string).
#[test]
fn functions_and_regexes() {
    let e = Engine::new();
    assert_eq!(owned(&e, "function($x){ $x }", "{}"), Some(json!("")));
    assert_eq!(owned(&e, "/ab+/", "{}"), Some(json!("")));
    assert_eq!(owned(&e, "{'f': $uppercase, 'n': 1}", "{}"), Some(json!({"f": "", "n": 1})));
}

/// The scratch is free again as soon as the call returns: results of earlier calls stay valid
/// while the same scratch serves later ones.
#[test]
fn result_outlives_scratch_reuse() {
    let e = Engine::new();
    let ex = e.compile(r#"{'v': v, 's': "lit" & k}"#).unwrap();
    let mut sc = Scratch::new();
    let mut kept = Vec::new();
    for i in 0..50 {
        let doc = e.parse_json(format!(r#"{{"v":{i},"k":"{i}"}}"#)).unwrap();
        kept.push(ex.evaluate_owned(&doc, &mut sc).unwrap().unwrap());
        sc.reset();
        sc.shrink_to(0);
    }
    for (i, v) in kept.iter().enumerate() {
        assert_eq!(*v, json!({"v": i, "s": format!("lit{i}")}));
    }
}

/// Compiles the expression and parses the input locally: neither outlives the call, the result
/// does.
fn compile_and_run(engine: &Engine, expr: &str, input: &str, scratch: &mut Scratch) -> Option<J> {
    let doc: Document = engine.parse_json(input).unwrap();
    engine.compile(expr).unwrap().evaluate_owned(&doc, scratch).unwrap()
}

fn compile_and_run_serde(engine: &Engine, expr: &str, input: J, scratch: &mut Scratch) -> Option<J> {
    let ex = engine.compile(expr).unwrap();
    ex.evaluate_serde_owned(&input, scratch).unwrap()
}

#[test]
fn result_outlives_expression_and_input() {
    let e = Engine::new();
    let mut sc = Scratch::new();
    let a = compile_and_run(&e, r#""const" & "ant""#, "{}", &mut sc);
    let b = compile_and_run(&e, "o.y", DOC, &mut sc);
    let c = compile_and_run_serde(&e, r#"{"lit": "x", "a": a}"#, json!({"a": [1]}), &mut sc);
    drop(sc);
    drop(e);
    assert_eq!(a, Some(json!("constant")));
    assert_eq!(b, Some(json!([true, null, {"z": "w"}])));
    assert_eq!(c, Some(json!({"lit": "x", "a": [1]})));
}

#[test]
fn result_is_send_and_leaves_its_thread() {
    fn is_send<T: Send + 'static>(_: &T) {}
    let e = Engine::new();
    let handles: Vec<_> = (0..4)
        .map(|i| {
            let e = e.clone();
            std::thread::spawn(move || {
                let mut sc = Scratch::new();
                compile_and_run(&e, &format!(r#"{{"i": {i}, "s": "t" & "{i}"}}"#), "{}", &mut sc)
            })
        })
        .collect();
    for (i, h) in handles.into_iter().enumerate() {
        let v = h.join().unwrap();
        is_send(&v);
        assert_eq!(v, Some(json!({"i": i, "s": format!("t{i}")})));
    }
}

#[test]
fn errors_pass_through() {
    let e = Engine::new();
    let doc = e.parse_json(DOC).unwrap();
    let json: J = serde_json::from_str(DOC).unwrap();
    let mut sc = Scratch::new();
    for (expr, code) in
        [(r#""a" + 1"#, "T2001"), ("s + 1", "T2001"), (r#"$number("abc")"#, "D3030"), ("$sum(o)", "T0412")]
    {
        let ex = e.compile(expr).unwrap();
        let plain = match ex.evaluate(&doc, &mut sc) {
            Ok(v) => panic!("{expr}: expected an error, got {v:?}"),
            Err(err) => err.code,
        };
        assert_eq!(plain, code, "{expr}");
        assert_eq!(ex.evaluate_owned(&doc, &mut sc).unwrap_err().code, code, "{expr}");
        assert_eq!(ex.evaluate_serde_owned(&json, &mut sc).unwrap_err().code, code, "{expr}");
    }
    // a value that evaluates but does not convert fails as `to_serde` does
    let ex = e.compile("1 / 0").unwrap();
    let want = ex.evaluate(&doc, &mut sc).unwrap().to_serde().unwrap_err().code;
    assert_eq!(ex.evaluate_owned(&doc, &mut sc).unwrap_err().code, want);
    assert_eq!(ex.evaluate_serde_owned(&json, &mut sc).unwrap_err().code, want);
    // a document of another engine, as with `evaluate`
    let other = Engine::new().parse_json("{}").unwrap();
    let ex = e.compile("1").unwrap();
    assert_eq!(ex.evaluate_owned(&other, &mut sc).unwrap_err().code, "D1040");
}

/// A value of `n` levels where both members of every object are the same value (2^n leaves).
fn dag(n: u32) -> String {
    format!("($f := function($n){{ $n = 0 ? 1 : ($c := $f($n-1); {{\"a\":$c,\"b\":$c}}) }}; $f({n}))")
}

/// A result that shares sub-values is small in the arena and huge as a tree: the conversion
/// stops with `D1015` instead of building it. Under an arena limit the cap is `max_arena_bytes`
/// nodes. (Without a limit the cap is `MAX_SERDE_NODES`, 2^26 nodes, which takes gigabytes to
/// reach, so it is not exercised here.)
#[test]
fn shared_structure_is_capped() {
    let e = Engine::new();
    let mut sc = Scratch::new();
    let doc = e.parse_json("{}").unwrap();
    let limited = |src: &str| {
        e.compile_with(src, CompileOptions::default().with_limits(Limits::new().with_max_arena_bytes(1 << 16))).unwrap()
    };
    // 2^18 leaves from a few KiB of arena: past 65,536 nodes
    let big = limited(&dag(17));
    assert_eq!(big.evaluate_owned(&doc, &mut sc).unwrap_err().code, "D1015");
    assert_eq!(big.evaluate_serde_owned(&json!({}), &mut sc).unwrap_err().code, "D1015");
    assert_eq!(big.evaluate_json("{}").unwrap_err().code, "D1015");
    // the scratch is usable afterwards
    assert_eq!(e.compile("1").unwrap().evaluate_owned(&doc, &mut sc).unwrap(), Some(json!(1)));
    // a shared result within the cap converts, and equals the JSON text
    let small = limited(&dag(8));
    let v = small.evaluate_owned(&doc, &mut sc).unwrap().unwrap();
    assert_eq!(serde_json::to_string(&v).unwrap(), small.evaluate_json("{}").unwrap());
}

const SPREAD: &[&str] = &[
    "$",
    "a",
    "a[0]",
    "a.($ * 2)",
    "$sum(a)",
    "$string(a)",
    "s",
    r#""lit""#,
    r#""x" & s"#,
    "o.y",
    "o.y[2].z",
    "items.k",
    "items{k: v}",
    "items^(>v).k",
    "items[v > 2]",
    "$keys(o)",
    "$merge([o, {'q': 1}])",
    "[1..5]",
    "a ~> $map(function($x){ $x + 0.25 })",
    "$count(items)",
    "$exists(missing)",
    "missing",
    "function($x){ $x }",
    "/re/",
    "{'f': $sum, 'v': [o.x, -0, 1e300]}",
    "$split('a,b,c', ',')",
    "$match('abc', /b/)",
    "items ~> | $ | {'w': v * 10} |",
];

/// `evaluate_owned` is `evaluate` followed by `to_serde`, with `None` for undefined.
#[test]
fn equals_evaluate_then_to_serde() {
    let e = Engine::new();
    let doc = e.parse_json(DOC).unwrap();
    let json: J = serde_json::from_str(DOC).unwrap();
    let mut sc = Scratch::new();
    for src in SPREAD {
        let ex = e.compile(src).unwrap();
        let v = ex.evaluate(&doc, &mut sc).unwrap();
        let expected = if v.is_undefined() { None } else { Some(v.to_serde().unwrap()) };
        assert_eq!(ex.evaluate_owned(&doc, &mut sc).unwrap(), expected, "{src}");
        let v = ex.evaluate_serde(&json, &mut sc).unwrap();
        let expected_serde = if v.is_undefined() { None } else { Some(v.to_serde().unwrap()) };
        assert_eq!(ex.evaluate_serde_owned(&json, &mut sc).unwrap(), expected_serde, "{src}");
        assert_eq!(expected, expected_serde, "{src}");
    }
}

/// With the Cranelift option the owned result is the same as without it.
#[cfg(feature = "cranelift")]
#[test]
fn cranelift_gives_the_same_owned_result() {
    let e = Engine::new();
    let input = r#"{"n":[1,2,3.5,4],"a":[{"b":1,"c":{"d":2.5}},{"b":-7.25,"c":{"d":0}}]}"#;
    let doc = e.parse_json(input).unwrap();
    let json: J = serde_json::from_str(input).unwrap();
    let mut sc = Scratch::new();
    let exprs = ["$sum(n)", "$max(a.b)", "$average(a.c.d)", "$count(n)", "{'s': $sum(n), 'm': $min(a.b)}", "n.($ * 2)"];
    for src in exprs.iter().chain(SPREAD) {
        let plain = e.compile(src).unwrap();
        let jit = e.compile_with(src, CompileOptions::default().with_cranelift(true)).unwrap();
        // the same value, or the same error code (some expressions of SPREAD fail on this input)
        let code = |r: jsonata2rust::error::Result<Option<J>>| r.map_err(|e| e.code);
        let want = code(plain.evaluate_owned(&doc, &mut sc));
        assert_eq!(code(jit.evaluate_owned(&doc, &mut sc)), want, "{src}");
        assert_eq!(code(jit.evaluate_serde_owned(&json, &mut sc)), want, "{src}");
    }
}
