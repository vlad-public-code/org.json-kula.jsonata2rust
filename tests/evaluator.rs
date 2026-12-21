//! Evaluator unit tests: lambdas, recursion, bindings, native function registration, limits.
use jsonata2rust::{CompileOptions, Engine, Limits, Scratch};
use serde_json::json;

fn eval(expr: &str, data: serde_json::Value) -> String {
    let engine = Engine::new();
    let e = engine.compile(expr).unwrap();
    let doc = engine.parse_json(data.to_string()).unwrap();
    let mut s = Scratch::new();
    let from_doc = e.evaluate(&doc, &mut s).map(|v| v.to_json_string().unwrap());
    let from_serde = e.evaluate_serde(&data, &mut s).map(|v| v.to_json_string().unwrap());
    match (from_doc, from_serde) {
        (Ok(a), Ok(b)) => {
            assert_eq!(a, b);
            a
        }
        (Err(a), Err(b)) => {
            assert_eq!(a.code, b.code);
            format!("ERR {}", a.code)
        }
        (a, b) => panic!("input kinds disagree: {a:?} vs {b:?}"),
    }
}

#[test]
fn deep_tail_recursion_does_not_overflow() {
    // runs on the default (2 MiB) test-thread stack
    let r = eval("($f := function($n, $acc){ $n = 0 ? $acc : $f($n - 1, $acc + $n) }; $f(1000000, 0))", json!(null));
    assert_eq!(r, "500000500000");
}

#[test]
fn mutual_tail_recursion() {
    let r = eval(
        "($even := function($n){ $n = 0 ? true : $odd($n - 1) }; $odd := function($n){ $n = 0 ? false : $even($n - 1) }; $even(100001))",
        json!(null),
    );
    assert_eq!(r, "false");
}

#[test]
fn closures_and_recursion() {
    assert_eq!(eval("($add := function($a){ function($b){ $a + $b } }; $add(2)(3))", json!(null)), "5");
    assert_eq!(eval("($fac := function($n){ $n <= 1 ? 1 : $n * $fac($n - 1) }; $fac(10))", json!(null)), "3628800");
    assert_eq!(eval("[1,2,3].($ * 2)", json!(null)), "[2,4,6]");
    assert_eq!(eval("$map([1,2,3], function($v, $i){ $v + $i })", json!(null)), "[1,3,5]");
}

#[test]
fn undefined_and_null() {
    assert_eq!(eval("a", json!({"b": 1})), "");
    assert_eq!(eval("a", json!({"a": null})), "null");
    assert_eq!(eval("a.b.c", json!({"a": {"b": [{"c": 1}, {"c": 2}]}})), "[1,2]");
    assert_eq!(eval("a[0]", json!({"a": [5]})), "5");
}

#[test]
fn errors_have_codes() {
    assert_eq!(eval("1 + 'a'", json!(null)), "ERR T2002");
    assert_eq!(eval("$undefined_fn()", json!(null)), "ERR T1006");
}

#[test]
fn bindings() {
    let engine = Engine::new();
    let e = engine.compile("$rate * price").unwrap();
    let mut b = e.bindings();
    b.set("rate", &json!(3)).unwrap();
    let data = json!({"price": 4});
    let mut s = Scratch::new();
    let v = e.evaluate_serde_with_opt(Some(&data), &b, &mut s).unwrap().unwrap();
    assert_eq!(v.to_json_string().unwrap(), "12");
    // a binding may shadow a built-in function name
    let e = engine.compile("$sum([1,2])").unwrap();
    let mut b = Engine::new().compile("1").unwrap().bindings();
    b.set("sum", &json!(7)).unwrap();
    let v = e.evaluate_serde_with_opt(Some(&json!(null)), &b, &mut s);
    assert!(v.is_err(), "shadowed built-in is no longer a function");
}

fn triple<'a>(
    _ctx: &mut jsonata2rust::api::Ctx<'a>,
    args: &[jsonata2rust::Value<'a>],
) -> jsonata2rust::error::Result<jsonata2rust::Value<'a>> {
    match args.first().and_then(|v| v.as_f64()) {
        Some(n) => Ok(jsonata2rust::Value::Number(n * 3.0)),
        None => Ok(jsonata2rust::Value::Undefined),
    }
}

#[test]
fn registered_native_function() {
    let engine = Engine::new();
    engine.register_function("triple", "<n:n>", triple).unwrap();
    let e = engine.compile("$triple(a) + 1").unwrap();
    let doc = engine.parse_json(r#"{"a": 5}"#).unwrap();
    let mut s = Scratch::new();
    assert_eq!(e.evaluate(&doc, &mut s).unwrap().to_json_string().unwrap(), "16");
    // signature validation applies
    let e = engine.compile("$triple('x')").unwrap();
    assert_eq!(e.evaluate(&doc, &mut s).unwrap_err().code, "T0410");
}

#[test]
fn limits_are_honoured() {
    let engine = Engine::new();
    let opts = CompileOptions::default().with_limits(Limits::new().with_max_depth(100).with_timeout_ms(5000));
    let e = engine.compile_with("($f := function($n){ 1 + $f($n + 1) }; $f(0))", opts).unwrap();
    let doc = engine.parse_json("null").unwrap();
    let mut s = Scratch::new();
    assert_eq!(e.evaluate(&doc, &mut s).unwrap_err().code, "D1011");
}

#[test]
fn eval_function() {
    assert_eq!(eval("$eval('1 + 2')", json!(null)), "3");
    assert_eq!(eval("$eval('a.b', {\"a\": {\"b\": 9}})", json!(null)), "9");
    assert_eq!(eval("($x := 5; $eval('$x * 2'))", json!(null)), "10");
    assert_eq!(eval("$eval('1 +')", json!(null)), "ERR D3120");
}

#[test]
fn explain_mentions_tuple_mode() {
    let engine = Engine::new();
    let e = engine.compile("a.b.%.c").unwrap();
    assert!(e.explain().contains("TUPLE-MODE"));
    let e = engine.compile("a.b.c").unwrap();
    assert!(!e.explain().contains("TUPLE-MODE"));
}

#[test]
fn evaluate_json_roundtrip() {
    let engine = Engine::new();
    let e = engine.compile("$sum(a.b)").unwrap();
    assert_eq!(e.evaluate_json(r#"{"a":[{"b":1},{"b":2}]}"#).unwrap(), "3");
}

#[test]
fn arena_bytes_limit_stops_runaway_allocation() {
    let engine = Engine::new();
    let opts = CompileOptions::default().with_limits(Limits::new().with_max_arena_bytes(1 << 20));
    // each level allocates a 40 KB string; the guard is checked at every lambda call (shallow: a debug
    // build's native frames are large and the test thread has a 2 MiB stack)
    let src = "($pad := $join($map([1..40000], function($i){'x'}), ''); \
               $f := function($n){ $n = 0 ? 0 : $count($pad & $string($n)) + $f($n - 1) }; $f(40))";
    let e = engine.compile_with(src, opts).unwrap();
    let doc = engine.parse_json("null").unwrap();
    let mut s = Scratch::new();
    assert_eq!(e.evaluate(&doc, &mut s).unwrap_err().code, "D1014");
    // without the limit the same expression succeeds
    let e = engine.compile(src).unwrap();
    assert!(e.evaluate(&doc, &mut s).is_ok());
}

#[test]
fn native_stack_guard_stops_deep_recursion_on_small_thread() {
    let engine = Engine::new();
    let doc = engine.parse_json("null").unwrap();
    let e = engine.compile("($f := function($n){ $n = 0 ? 0 : 1 + $f($n - 1) }; $f(2700))").unwrap();
    let h = std::thread::Builder::new()
        .stack_size(1 << 20)
        .spawn(move || {
            let mut s = Scratch::new();
            e.evaluate(&doc, &mut s).map(|_| ()).map_err(|e| e.code.clone())
        })
        .unwrap();
    // must fail cleanly (D1011) instead of overflowing the native stack
    assert_eq!(h.join().unwrap(), Err("D1011".to_string()));
}
