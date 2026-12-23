//! Differential tests for the Cranelift back end: every expression must give the same JSON (or the
//! same error code) with and without `CompileOptions::with_cranelift(true)`, on ordinary inputs and on inputs built to
//! make the native kernels deopt (non-finite or mixed types, arrays where objects are expected,
//! missing fields, foreign `serde_json` input).
#![cfg(feature = "cranelift")]
use jsonata2rust::runtime::value::NativeFn;
use jsonata2rust::{api::Ctx, error::Result, Bindings, CompileOptions, Engine, Scratch, Value};

const INPUTS: &[&str] = &[
    r#"{"a":[{"b":1,"c":{"d":2.5}},{"b":3,"c":{"d":-0.0}},{"b":-7.25,"c":[{"d":1},{"d":2}]}],"n":[1,2,3,4,5]}"#,
    r#"{"a":[{"b":1},{"b":"x"}],"n":[1,"2",3]}"#,
    r#"{"a":[{"b":[1,2]},{"b":3}],"n":[]}"#,
    r#"{"a":{"b":5,"c":{"d":0}},"n":[0,-0.0,0]}"#,
    r#"{"a":[],"n":[1e308,1e308]}"#,
    r#"{"a":[{"b":null},{"c":1},{"b":true}],"n":[[1,2],[3]]}"#,
    r#"{"a":[[{"b":1}],{"b":2}],"n":7}"#,
    r#"{"x":1}"#,
    r#"[{"b":1},{"b":2}]"#,
    r#"{"a":[{"b":1,"z":1},{"z":2,"b":4},{"b":2}],"n":[3,1,2]}"#,
];

const EXPRS: &[&str] = &[
    "$sum(a.b)",
    "$count(a.b)",
    "$max(a.b)",
    "$min(a.b)",
    "$average(a.b)",
    "$sum(a.c.d)",
    "$count(a.c.d)",
    "$max(a.c.d)",
    "$min(a.c.d)",
    "$average(a.c.d)",
    "$sum(n)",
    "$count(n)",
    "$max(n)",
    "$min(n)",
    "$average(n)",
    "$sum(b)",
    "$count(b)",
    "$max(b)",
    "$min(z)",
    "($v := a; $sum($v.b))",
    "($v := a.c; $count($v.d))",
    "($v := n; $max($v))",
];

const INPUTS2: &[&str] = &[
    r#"{"items":[{"n":1,"s":"abc","b":true},{"n":2,"s":"abd","b":false},{"n":3,"s":"abc","b":true},{"n":-4,"s":"","b":false},{"n":0,"s":"abcdefghijkl","b":true}],"nums":[1,2,3,4,5,6,-3,0,-0.0]}"#,
    r#"{"items":[{"n":1},{"s":"abc"},{"n":null,"s":null},{"n":"1","s":1},{"b":1},{"n":2.5,"s":"abcdefgh"}],"nums":[1,"2",3]}"#,
    r#"{"items":[{"n":1,"s":"abc","b":true},5,"x",{"n":3,"s":"abc"}],"nums":[]}"#,
    r#"{"items":[{"n":[1,2],"s":"abc"},{"n":3}],"nums":[1e308,-1e308,2]}"#,
    r#"{"items":{"n":5,"s":"abc","b":true},"nums":7}"#,
    r#"{"items":[],"nums":[0,0,0]}"#,
    r#"{"items":[{"n":7,"s":"a very long string of more than sixteen bytes","b":false},{"n":8,"s":"a very long string of more than sixteen bytes!","b":true}],"nums":[10,11,12,13]}"#,
];

const EXPRS2: &[&str] = &[
    "$count(items[n > 1])",
    "$count(items[n >= 1])",
    "$count(items[n < 3])",
    "$count(items[n <= 2])",
    "$count(items[n = 2])",
    "$count(items[n != 2])",
    "$count(items[s = \"abc\"])",
    "$count(items[s != \"abc\"])",
    "$count(items[s = \"\"])",
    "$count(items[s = \"abcdefgh\"])",
    "$count(items[s = \"abcdefghijkl\"])",
    "$count(items[s = \"a very long string of more than sixteen bytes\"])",
    "$count(items[b = true])",
    "$count(items[b = false])",
    "$count(items[b != true])",
    "$count(items[n % 2 = 0])",
    "$count(items[n % 3 = 1])",
    "$count(items[n % 0 = 1])",
    "$count(items[(n - 10) % 4 = 0])",
    "$count(items[n > 1 and n < 4])",
    "$count(items[n < 2 or s = \"abd\"])",
    "$count(items[n > 1 and s = \"abc\" or b = true])",
    "$count(items[-n < -1])",
    "$count(items[n * 2 + 1 > 4])",
    "$count(items[n / 0 > 1])",
    "$count(items[n = s])",
    "$count(items[n < s])",
    "$count(items[s < \"b\"])",
    "$count(items[n and s])",
    "$count(items[s or b])",
    "$count(items[b and n])",
    "$exists(items[n > 100])",
    "$exists(items[n > 2])",
    "$exists(items[s = \"abc\"])",
    "($t := 2; $count(items[n > $t]))",
    "($t := \"abc\"; $count(items[s = $t]))",
    "($t := 2; $exists(items[n * $t > 4]))",
    "$count(nums[$ > 2])",
    "$count(nums[$ % 2 = 0])",
    "$count(nums[$ = 0])",
    "$count(nums[$ != 0])",
    "$count(nums[-$ > 1])",
    "($v := items; $count($v[n > 1]))",
    "($v := items; $count($v[s = \"abc\" and b = true]))",
    "$count(items[n > 1 and (s = \"abc\" or b = false)])",
    "$count(items[n + s > 1])",
];

const INPUTS3: &[&str] = &[
    r#"{"n":[1,2,3,4,5,6],"items":[{"price":10,"qty":2},{"price":60,"qty":3},{"price":70,"qty":9}]}"#,
    r#"{"n":[1,"2",3],"items":[{"price":10},{"qty":1},{"price":"x","qty":2}]}"#,
    r#"{"n":[],"items":[]}"#,
    r#"{"n":7,"items":{"price":5,"qty":6}}"#,
    r#"{"n":[1.5,-2,0,-0.0,1e300],"items":[{"price":1e300,"qty":1e300}]}"#,
    r#"{"n":[[1,2],[3]],"items":[1,2,3]}"#,
    r#"{"n":[5],"items":[{"price":1,"qty":1}]}"#,
    r#"{"n":[-7,7,-8,8,0],"items":[{"price":55,"qty":4},{"price":null,"qty":4},{"price":99,"qty":1}]}"#,
];

const EXPRS3: &[&str] = &[
    "$map(n, function($x){ $x * 2 })",
    "$map(n, function($x, $i){ $x * $i })",
    "$map(n, function($x){ -$x })",
    "$map(n, function($x){ $x / 0 })",
    "$map(n, function($x){ $x % 3 })",
    "$map(n, function($x){ $x + \"a\" })",
    "$map(n, function($x){ $x > 2 })",
    "$map(n, function($x){ $x > 2 and $x < 5 })",
    "$map(n, function($x){ $x.a })",
    "$map(items, function($i){ $i.price * $i.qty })",
    "$sum($map(items, function($i){ $i.price * $i.qty }))",
    "$map(items, function($i){ $i.price > 50 })",
    "$map(items, function($i, $k){ $i.price + $k })",
    "($k := 3; $map(n, function($x){ $x * $k }))",
    "($k := 3; $j := 4; $map(n, function($x){ $x * $k + $j }))",
    "$map(5, function($x){ $x * 2 })",
    "$filter(n, function($x){ $x % 2 = 0 })",
    "$filter(n, function($x){ $x > 1 and $x < 6 })",
    "$filter(n, function($x, $i){ $i > 1 })",
    "$filter(items, function($i){ $i.price > 50 and $i.qty < 5 })",
    "$count($filter(items, function($i){ $i.price > 50 and $i.qty < 5 }))",
    "$filter(n, function($x){ $x })",
    "$filter(n, function($x){ $x.a = 1 })",
    "($t := 3; $filter(n, function($x){ $x > $t }))",
    "$reduce(n, function($a, $b){ $a + $b })",
    "$reduce(n, function($a, $b){ $a + $b }, 100)",
    "$reduce(n, function($a, $b){ $a * $b }, 1)",
    "$reduce(items, function($a, $i){ $a + $i.price }, 0)",
    "$reduce(n, function($a, $b){ $a - $b })",
    "$reduce(n, function($a, $b){ $a > $b })",
    "($k := 2; $reduce(n, function($a, $b){ $a + $b * $k }, 0))",
    "$reduce(n, function($a, $b){ $a + $b }, \"s\")",
    "$reduce(items, function($a, $i){ $a.price + $i.price })",
];

fn run(engine: &Engine, expr: &str, input: &str, jit: bool, serde: bool) -> String {
    let e = match engine.compile_with(expr, CompileOptions::default().with_cranelift(jit)) {
        Ok(e) => e,
        Err(e) => return format!("compile error {}", e.code),
    };
    eval(&e, engine, input, serde)
}

/// The same expression through the generic closures only (no fused paths, no kernels): an oracle
/// that does not share the fused code the JIT replaces.
fn run_ref(engine: &Engine, expr: &str, input: &str, serde: bool) -> String {
    let e = match engine.compile_reference(expr) {
        Ok(e) => e,
        Err(e) => return format!("compile error {}", e.code),
    };
    eval(&e, engine, input, serde)
}

/// Closures, JIT and reference agree on `expr` over `input` (document and foreign input).
fn check(engine: &Engine, expr: &str, input: &str) {
    for serde in [false, true] {
        let a = run(engine, expr, input, false, serde);
        let b = run(engine, expr, input, true, serde);
        let c = run_ref(engine, expr, input, serde);
        assert_eq!(a, b, "closures vs JIT: expr {expr} input {input} serde {serde}");
        assert_eq!(a, c, "closures vs reference: expr {expr} input {input} serde {serde}");
    }
}

fn eval(e: &jsonata2rust::Expression, engine: &Engine, input: &str, serde: bool) -> String {
    let mut sc = Scratch::new();
    let r = if serde {
        let j: serde_json::Value = serde_json::from_str(input).unwrap();
        e.evaluate_serde(&j, &mut sc).and_then(|v| v.to_json_string())
    } else {
        let d = engine.parse_json(input).unwrap();
        e.evaluate(&d, &mut sc).and_then(|v| v.to_json_string())
    };
    match r {
        Ok(s) => s,
        Err(e) => format!("error {}", e.code),
    }
}

#[test]
fn jit_matches_closures() {
    let engine = Engine::new();
    let mut n = 0;
    for input in INPUTS {
        for expr in EXPRS {
            for serde in [false, true] {
                let a = run(&engine, expr, input, false, serde);
                let b = run(&engine, expr, input, true, serde);
                assert_eq!(a, b, "expr {expr} input {input} serde {serde}");
                let c = run_ref(&engine, expr, input, serde);
                assert_eq!(a, c, "reference: expr {expr} input {input} serde {serde}");
                n += 1;
            }
        }
    }
    assert!(n > 400);
}

#[test]
fn jit_filters_match_closures() {
    let engine = Engine::new();
    let mut n = 0;
    for input in INPUTS2 {
        for expr in EXPRS2 {
            for serde in [false, true] {
                let a = run(&engine, expr, input, false, serde);
                let b = run(&engine, expr, input, true, serde);
                assert_eq!(a, b, "expr {expr} input {input} serde {serde}");
                let c = run_ref(&engine, expr, input, serde);
                assert_eq!(a, c, "reference: expr {expr} input {input} serde {serde}");
                n += 1;
            }
        }
    }
    assert!(n > 500);
}

#[test]
fn jit_hof_matches_closures() {
    let engine = Engine::new();
    let mut n = 0;
    for input in INPUTS3 {
        for expr in EXPRS3 {
            for serde in [false, true] {
                let a = run(&engine, expr, input, false, serde);
                let b = run(&engine, expr, input, true, serde);
                assert_eq!(a, b, "expr {expr} input {input} serde {serde}");
                let c = run_ref(&engine, expr, input, serde);
                assert_eq!(a, c, "reference: expr {expr} input {input} serde {serde}");
                n += 1;
            }
        }
    }
    assert!(n > 400);
}

#[test]
fn jit_hof_kernels_are_built() {
    let engine = Engine::new();
    for (x, tag) in [
        ("$map(n, function($x){ $x * 2 })", "Map("),
        ("$filter(items, function($i){ $i.price > 50 and $i.qty < 5 })", "Filter("),
        ("$reduce(n, function($a, $b){ $a + $b })", "Reduce("),
    ] {
        let e = engine.compile_with(x, CompileOptions::default().with_cranelift(true)).unwrap();
        assert!(e.explain().contains(tag), "{x}: {}", e.explain());
    }
}

#[test]
fn jit_filter_kernels_are_built() {
    let engine = Engine::new();
    let e = engine
        .compile_with("$count(items[n > 1 and s = \"abc\"])", CompileOptions::default().with_cranelift(true))
        .unwrap();
    assert!(e.explain().contains("Count["), "{}", e.explain());
}

#[test]
fn jit_kernels_are_built() {
    let engine = Engine::new();
    let e = engine.compile_with("$sum(a.b)", CompileOptions::default().with_cranelift(true)).unwrap();
    assert!(e.explain().contains("Sum(a.b)"), "{}", e.explain());
}

const INPUTS4: &[&str] = &[
    r#"{"a":{"b":[{"c":2,"d":3},{"c":4,"d":5},{"c":6}]}}"#,
    r#"{"a":[{"b":{"c":1,"d":2}},{"b":[{"c":3,"d":4},{"c":5,"d":6}]}]}"#,
    r#"{"a":{"b":{"c":"x","d":2}}}"#,
    r#"{"a":{"b":[1,2,3]}}"#,
    r#"{"a":{"b":[]}}"#,
    r#"{"a":{"b":[{"c":1e308,"d":10},{"c":-0.0,"d":1}]}}"#,
    r#"{"a":{"b":[{"c":[1,2],"d":3}]}}"#,
    r#"{"a":{"b":[[{"c":1,"d":2}]]}}"#,
    r#"{"a":5}"#,
    r#"{"x":1}"#,
    r#"{"a":{"b":[{"c":true,"d":false},{"c":null,"d":1}]}}"#,
    r#"{"a":{"b":[{"c":0,"d":0},{"c":7,"d":-3}]}}"#,
];

const EXPRS4: &[&str] = &[
    "$sum(a.b.(c * d))",
    "$sum(a.b.(c + d))",
    "$sum(a.b.(c - d * 2))",
    "$sum(a.b.(c / d))",
    "$max(a.b.(c * d))",
    "$min(a.b.(c * d))",
    "$average(a.b.(c * d))",
    "$count(a.b.(c * d))",
    "$count(a.b.(c > d))",
    "$count(a.b.(c and d))",
    "$sum(a.b.(-c))",
    "$sum(a.b.(c % 2))",
    "$sum(a.b.(c * 2))",
    "$sum(a.b.(c * d + 1))",
    "$max(a.b.(c > d))",
    "$sum(a.(b.c * 2))",
    "$sum(a.b.(c = \"x\"))",
    "$count(a.b.(c = \"x\"))",
];

#[test]
fn jit_chain_expr_matches_closures() {
    let engine = Engine::new();
    let mut n = 0;
    for input in INPUTS4 {
        for expr in EXPRS4 {
            for serde in [false, true] {
                let a = run(&engine, expr, input, false, serde);
                let b = run(&engine, expr, input, true, serde);
                assert_eq!(a, b, "expr {expr} input {input} serde {serde}");
                let c = run_ref(&engine, expr, input, serde);
                assert_eq!(a, c, "reference: expr {expr} input {input} serde {serde}");
                n += 1;
            }
        }
    }
    assert!(n > 400);
}

#[test]
fn jit_chain_expr_kernels_are_built() {
    let engine = Engine::new();
    let e = engine.compile_with("$sum(a.b.(c * d))", CompileOptions::default().with_cranelift(true)).unwrap();
    assert!(e.explain().contains("Sum(a.b.("), "{}", e.explain());
}

// ---------------------------------------------------------------------------------------------
// regressions: foreign arrays, shadowed built-ins, `$reduce` validation, dictionary objects
// ---------------------------------------------------------------------------------------------

/// A counting filter whose predicate does not read the element, over a foreign array, must
/// count every item (the kernel used to treat the whole `serde_json` array as one item).
#[test]
fn filter_with_element_free_predicate_over_foreign_input() {
    let engine = Engine::new();
    let cases: &[(&str, &str)] = &[
        ("($t := $count(other); $count(items[$t > 0]))", r#"{"items":[1,2,3],"other":[1]}"#),
        ("($t := $count(other) + 5; $exists(items[$t > 5]))", r#"{"items":[],"other":[1]}"#),
        ("($t := $count(other) + 5; $exists(items[$t > 5]))", r#"{"items":[1],"other":[1]}"#),
        ("($o := {\"x\": $count(other)}; $count(items[$o.x > 0]))", r#"{"items":[1,2,3],"other":[1,2]}"#),
        ("($o := {\"x\": $count(other)}; $count(items[$o.x > 5]))", r#"{"items":[1,2,3],"other":[1,2]}"#),
        ("($v := items; $t := $count(other); $count($v[$t = 1]))", r#"{"items":[{"a":1},{"a":2}],"other":[1]}"#),
        ("($t := $count(other); $count(items[$t > 0 and n > 1]))", r#"{"items":[{"n":1},{"n":2}],"other":[1]}"#),
        ("($t := $count(other); $count(items[$t > 0]))", r#"{"items":{"n":1},"other":[1]}"#),
        ("($t := $count(other); $count(items[$t > 0]))", r#"{"items":"x","other":[1]}"#),
        // lambda parameters are definitely bound, so the predicate compiles to a kernel
        ("(function($t){ 0 + $count(items[$t > 0]) })($count(other))", r#"{"items":[1,2,3],"other":[1]}"#),
        ("(function($t){ $not($not($exists(items[$t > 5]))) })($count(other) + 5)", r#"{"items":[],"other":[1]}"#),
        ("(function($t){ $not($not($exists(items[$t > 5]))) })($count(other) + 5)", r#"{"items":[7],"other":[1]}"#),
        ("(function($o){ 0 + $count(items[$o.x > 0]) })({\"x\": $count(other)})", r#"{"items":[1,2,3],"other":[1,2]}"#),
        ("(function($t){ 0 + $count(items[$t > 0]) })($count(other))", r#"{"items":{"n":1},"other":[1]}"#),
        ("(function($t){ 0 + $count(items[$t > 0]) })($count(other))", r#"{"items":[[1,2],[3]],"other":[1]}"#),
        (
            "(function($t){ 0 + $count(items[$t > 0 and n > 1]) })($count(other))",
            r#"{"items":[{"n":1},{"n":2}],"other":[1]}"#,
        ),
    ];
    for (expr, input) in cases {
        check(&engine, expr, input);
    }
    assert_eq!(run(&engine, cases[0].0, cases[0].1, true, true), "3");
    assert_eq!(run(&engine, cases[1].0, cases[1].1, true, true), "false");
    assert_eq!(run(&engine, cases[9].0, cases[9].1, true, true), "3");
    // the element-free predicate gets no kernel (nothing to gain); one that reads the element does
    let opts = CompileOptions::default().with_cranelift(true);
    let free = engine.compile_with(cases[9].0, opts).unwrap().explain();
    assert!(!free.contains("Count["), "{free}");
    let reads = engine.compile_with(cases[15].0, opts).unwrap().explain();
    assert!(reads.contains("Count["), "{reads}");
    assert_eq!(run(&engine, cases[10].0, cases[10].1, true, true), "false");
}

fn always_null<'a>(_c: &mut Ctx<'a>, _a: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(Value::Null)
}

static MY_NATIVE: NativeFn = NativeFn { name: "mine", min_args: 0, max_args: u8::MAX, call: always_null };

const SHADOW_INPUT: &str = r#"{"a":[{"b":1},{"b":2}],"items":[{"n":1,"s":"x"},{"n":3,"s":"y"}],"n":[1,2,3]}"#;
const SHADOW_EXPRS: &[&str] = &[
    "$sum(a.b)",
    "$count(a.b)",
    "$max(a.b)",
    "$min(a.b)",
    "$average(a.b)",
    "$sum(a.(b * 2))",
    "$count(items[n > 1])",
    "$exists(items[n > 1])",
    "items{s: $sum(n)}",
    "items{s: {\"t\": $sum(n), \"c\": $count($)}}",
    "$map(n, function($x){ $x * 2 })",
    "$filter(n, function($x){ $x > 1 })",
    "$reduce(n, function($a, $b){ $a + $b })",
];

/// A native registered on the engine under a built-in's name replaces it in the fused paths and
/// in the kernels too.
#[test]
fn registered_natives_shadow_fused_builtins() {
    let engine = Engine::new();
    for name in ["sum", "count", "exists", "max", "min", "average", "map", "filter", "reduce"] {
        engine.register_function(name, "", always_null).unwrap();
    }
    for expr in SHADOW_EXPRS {
        check(&engine, expr, SHADOW_INPUT);
        let r = run(&engine, expr, SHADOW_INPUT, true, false);
        assert!(r.contains("null"), "{expr}: {r}");
    }
}

/// Built-ins shadowed by a variable (`$map := ...`) or by `Bindings::set_function`.
#[test]
fn variable_and_binding_shadowed_builtins() {
    let engine = Engine::new();
    for expr in SHADOW_EXPRS {
        let Some(name) = expr.strip_prefix('$').and_then(|x| x.split('(').next()) else { continue };
        let bound = format!("(${name} := function(){{ \"mine\" }}; {expr})");
        check(&engine, &bound, SHADOW_INPUT);
        assert_eq!(run(&engine, &bound, SHADOW_INPUT, true, false), "\"mine\"", "{bound}");
    }
    // `Bindings::set_function`
    let doc = engine.parse_json(SHADOW_INPUT).unwrap();
    for (name, expr) in
        [("map", "$map(n, function($x){ $x * 2 })"), ("sum", "$sum(a.b)"), ("count", "$count(items[n > 1])")]
    {
        let mut b = Bindings::new();
        b.set_function(name, &MY_NATIVE);
        for jit in [false, true] {
            let e = engine.compile_with(expr, CompileOptions::default().with_cranelift(jit)).unwrap();
            let mut sc = Scratch::new();
            let r = e.evaluate_with(&doc, &b, &mut sc).unwrap().to_json_string().unwrap();
            assert_eq!(r, "null", "{expr} jit {jit}");
        }
    }
}

/// `$reduce` validates its initial value (signature `j`) before any kernel runs.
#[test]
fn reduce_kernel_does_not_skip_signature_validation() {
    let engine = Engine::new();
    for expr in [
        "$reduce([1,2], function($a, $b){ $b * 2 }, $uppercase)",
        "$reduce([], function($a, $b){ $a + $b }, $uppercase)",
        "$reduce(n, function($a, $b){ $b * 2 }, $uppercase)",
        "$reduce(n, function($a, $b){ $b * 2 }, function($x){ $x })",
        "$map(n, function($x){ $x * 2 }, 5)",
    ] {
        check(&engine, expr, INPUTS3[0]);
    }
    assert_eq!(
        run(&engine, "$reduce([1,2], function($a, $b){ $b * 2 }, $uppercase)", "{}", true, false),
        "error T0410"
    );
}

fn wide_object(i: usize, reverse: bool) -> String {
    let mut keys: Vec<String> = (0..200).map(|k| format!("\"k{k}\":{k}")).collect();
    keys.push(format!("\"n\":{i}"));
    keys.push(format!("\"s\":\"{}\"", if i % 2 == 0 { "abc" } else { "abd" }));
    keys.push(format!("\"o\":{{\"p\":{}}}", i * 2));
    if reverse {
        keys.reverse();
    }
    format!("{{{}}}", keys.join(","))
}

/// Objects in dictionary mode (more than `MAX_SHAPE_KEYS` keys) go through `field_slow`'s
/// dictionary branch.
#[test]
fn dictionary_mode_objects() {
    let engine = Engine::new();
    let items: Vec<String> = (0..6).map(|i| wide_object(i, i % 3 == 0)).collect();
    let input = format!("{{\"items\":[{}],\"one\":{}}}", items.join(","), wide_object(7, false));
    for expr in [
        "$sum(items.n)",
        "$count(items.k150)",
        "$max(items.o.p)",
        "$sum(items.(n * k3))",
        "$count(items[n > 2])",
        "$count(items[s = \"abc\" and k199 = 199])",
        "$map(items, function($i){ $i.n * $i.k5 })",
        "$filter(items, function($i){ $i.n > 2 }).n",
        "$reduce(items, function($a, $i){ $a + $i.k10 }, 0)",
        "$sum(one.n)",
        "$count(one[n > 2])",
    ] {
        check(&engine, expr, &input);
    }
}

const SHAPE_INPUTS: &[&str] = &[
    r#"{"items":[{"n":1,"s":"abc","o":{"p":1}},{"s":"abd","n":2,"o":{"p":2}}],"k":3}"#,
    r#"{"items":[{"z":0,"n":5,"s":"abc","o":{"q":0,"p":3}},{"n":6}],"k":1}"#,
    r#"{"k":2,"items":[{"o":{"p":9},"s":"abc","n":7},{"n":[1,2]},{"n":"x"}]}"#,
    r#"{"items":{"n":4,"s":"abc","o":[{"p":1},{"p":2}]},"k":0}"#,
    r#"{"items":[{"a":1,"b":2,"c":3,"n":8,"s":"","o":{"p":-1}}],"k":5}"#,
];

const SHAPE_EXPRS: &[&str] = &[
    "$sum(items.n)",
    "$count(items.n)",
    "$sum(items.o.p)",
    "$sum(items.(n * 2))",
    "$count(items[n > 1])",
    "$count(items[s = \"abc\" and n > $$.k])",
    "$map(items, function($i){ $i.n + 1 })",
    "$filter(items, function($i){ $i.n > 1 }).n",
    "$reduce(items, function($a, $i){ $a + $i.n }, 0)",
];

/// One compiled expression evaluated over many inputs whose objects have different key orders,
/// so the inline caches keep being re-targeted.
#[test]
fn shape_changes_across_evaluations_of_one_expression() {
    let engine = Engine::new();
    for expr in SHAPE_EXPRS {
        let ej = engine.compile_with(expr, CompileOptions::default().with_cranelift(true)).unwrap();
        let ec = engine.compile_with(expr, CompileOptions::default()).unwrap();
        let er = engine.compile_reference(expr).unwrap();
        for _round in 0..3 {
            for input in SHAPE_INPUTS {
                for serde in [false, true] {
                    let a = eval(&ec, &engine, input, serde);
                    let b = eval(&ej, &engine, input, serde);
                    let c = eval(&er, &engine, input, serde);
                    assert_eq!(a, b, "JIT: expr {expr} input {input} serde {serde}");
                    assert_eq!(a, c, "reference: expr {expr} input {input} serde {serde}");
                }
            }
        }
    }
}

/// One JIT expression evaluated from many threads at once (racing inline-cache updates).
#[test]
fn concurrent_evaluation_of_one_jit_expression() {
    let engine = Engine::new();
    let docs: Vec<_> = SHAPE_INPUTS.iter().map(|i| engine.parse_json(i).unwrap()).collect();
    for expr in SHAPE_EXPRS {
        let ej = engine.compile_with(expr, CompileOptions::default().with_cranelift(true)).unwrap();
        let expected: Vec<String> = SHAPE_INPUTS.iter().map(|i| run(&engine, expr, i, false, false)).collect();
        std::thread::scope(|s| {
            for t in 0..8 {
                let (ej, docs, expected) = (&ej, &docs, &expected);
                s.spawn(move || {
                    let mut sc = Scratch::new();
                    for k in 0..400 {
                        let i = (k + t) % docs.len();
                        let r = match ej.evaluate(&docs[i], &mut sc) {
                            Ok(v) => v.to_json_string().map_err(|e| e.code.clone()),
                            Err(e) => Err(e.code.clone()),
                        };
                        let r = match r {
                            Ok(s) => s,
                            Err(c) => format!("error {c}"),
                        };
                        assert_eq!(r, expected[i], "expr {expr} input {i}");
                    }
                });
            }
        });
    }
}

/// Roots built at run time (object constructors, `$merge`), variables holding foreign
/// containers, maximal chains with arrays at every level, constructed arrays and long `$map`s.
#[test]
fn kernels_on_unusual_roots() {
    let engine = Engine::new();
    let input = r#"{"items":[{"price":10,"qty":2},{"price":60,"qty":3},{"price":7,"qty":9}],"n":[1,2,3],
        "a":[{"b":[{"c":{"d":[{"e":1},{"e":2}]}},{"c":[{"d":{"e":3}}]}]},{"b":{"c":{"d":{"e":4}}}}]}"#;
    for expr in [
        "($objs := items.{\"v\": price * 2}; $sum($objs.v))",
        "($objs := items.{\"v\": price * 2}; $count($objs[v > 20]))",
        "($m := $merge(items); $count(items[price > $m.price]))",
        "($m := $merge(items); $map(items, function($i){ $i.price * $m.qty }))",
        "($o := items[0]; $count(items[price >= $o.price]))",
        "($o := items[0]; $filter(items, function($i){ $i.price > $o.price }).price)",
        "($a := n; $filter(items, function($i){ $i.price > $a }))",
        "($a := n; $count(items[price > $a]))",
        "$sum(a.b.c.d.e)",
        "$count(a.b.c.d.e)",
        "$max(a.b.c.d.e)",
        "$sum(a.b.c.d.(e * 2))",
        "$sum(a.b.c.d.e.f)",
        "$map([1, 2, 3], function($x){ $x * 2 })",
        "$map([n, 5], function($x){ $x * 2 })",
        "$filter([1, 2, 3, 4], function($x){ $x % 2 = 0 })",
        "$reduce([1, 2, 3], function($a, $b){ $a + $b })",
        "$sum([1, 2, 3])",
        "$count([items, items][price > 9])",
        "$sum($map([1..100000], function($x, $i){ $i }))",
        "$map([1..100000], function($x, $i){ $i })[-1]",
    ] {
        check(&engine, expr, input);
    }
    // variables bound to foreign containers through `Bindings::set`
    let doc = engine.parse_json(input).unwrap();
    let mut b = Bindings::new();
    b.set("v", &serde_json::json!([{"price": 1}, {"price": 70}, {"price": [1, 2]}])).unwrap();
    b.set("o", &serde_json::json!({"price": 9, "x": [1]})).unwrap();
    b.set("t", &serde_json::json!(5)).unwrap();
    for expr in [
        "$count($v[price > 5])",
        "$sum($v.price)",
        "$count(items[price > $o.price])",
        "$map(items, function($i){ $i.price * $o.price })",
        "$filter(items, function($i){ $i.price > $o.x })",
        "$count(items[$t > 1])",
        "$map($v, function($i){ $i.price * 2 })",
    ] {
        let mut out = Vec::new();
        for jit in [false, true] {
            let e = engine.compile_with(expr, CompileOptions::default().with_cranelift(jit)).unwrap();
            let mut sc = Scratch::new();
            out.push(match e.evaluate_with(&doc, &b, &mut sc) {
                Ok(v) => v.to_json_string().unwrap_or_default(),
                Err(e) => format!("error {}", e.code),
            });
        }
        let e = engine.compile_reference(expr).unwrap();
        let mut sc = Scratch::new();
        out.push(match e.evaluate_with(&doc, &b, &mut sc) {
            Ok(v) => v.to_json_string().unwrap_or_default(),
            Err(e) => format!("error {}", e.code),
        });
        assert_eq!(out[0], out[1], "JIT: {expr}");
        assert_eq!(out[0], out[2], "reference: {expr}");
    }
}

/// A filter that keeps exactly one item that is an array yields that array (a one-item sequence
/// is its item): `$count` then counts its items. The native filter kernel only counts accepted
/// items, so that case must reach the general code.
#[test]
fn counting_filter_that_keeps_one_array() {
    let engine = Engine::new();
    let inputs = [
        r#"{"n":[[1,2,3]]}"#,
        r#"{"n":[[1,2,3],[4]]}"#,
        r#"{"n":[[1,2],[3,4]]}"#,
        r#"{"n":[[]]}"#,
        r#"{"n":[[[1,2],[3]]]}"#,
        r#"{"n":[[1,2],5]}"#,
        r#"{"n":[5,[1,2]]}"#,
        r#"{"n":[{"k":1}]}"#,
        r#"{"n":[[{"k":1},{"k":2}]]}"#,
        r#"{"n":[]}"#,
        r#"{"n":[1,2,3]}"#,
        r#"{"n":[1]}"#,
    ];
    let exprs = [
        "$count(n[true])",
        "$count(n[1 = 1])",
        "$count(n[$ != 0])",
        "$count(n[$ != 5])",
        "$count(n[$ = 5])",
        "$exists(n[true])",
        "$exists(n[$ != 5])",
        "($t := true; $count(n[$t]))",
        "($v := n; $count($v[true]))",
        "($v := n; $count($v[$ != 5]))",
        "($v := n; $exists($v[$ != 5]))",
        "($e := [[1,2]]; $count($e[true]))",
        "($e := [[1,2],[3]]; $count($e[true]))",
        "($e := [[]]; $count($e[true]))",
    ];
    for input in inputs {
        for expr in exprs {
            check(&engine, expr, input);
        }
    }
    for (expr, input, want) in [
        ("$count(a[$exists($)])", r#"{"a":[[1,2,3]]}"#, "3"),
        ("$count(a[$count($) > 1])", r#"{"a":[[1,2,3],[4]]}"#, "3"),
        ("($e := [[1,2]]; $count($e[$exists($)]))", "{}", "2"),
        ("$count(b[$exists(c)])", r#"{"b":[[{},{"b":null,"c":"s","a":{"c":null}}],[]]}"#, "2"),
    ] {
        check(&engine, expr, input);
        assert_eq!(run(&engine, expr, input, true, false), want, "{expr}");
    }
    let e = engine.compile_with("$count(n[$ != 5])", CompileOptions::default().with_cranelift(true)).unwrap();
    assert!(e.explain().contains("Count["), "{}", e.explain());
    assert_eq!(e.evaluate_json(r#"{"n":[[1,2,3],5]}"#).unwrap(), "3");
    assert_eq!(e.evaluate_json(r#"{"n":[[1,2,3],[4]]}"#).unwrap(), "2");
}

/// What `explain()` says about the back end.
#[test]
fn explain_reports_the_jit_state() {
    let engine = Engine::new();
    let e = engine.compile_with("a & b", CompileOptions::default().with_cranelift(true)).unwrap();
    assert!(e.explain().contains("cranelift: no eligible sites"), "{}", e.explain());
    let lim = jsonata2rust::Limits::new().with_timeout_ms(1000);
    let e = engine.compile_with("$sum(a.b)", CompileOptions::default().with_cranelift(true).with_limits(lim)).unwrap();
    assert!(e.explain().contains("cranelift: not used (limits configured)"), "{}", e.explain());
}
