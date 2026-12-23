//! Regression tests: panics, engine mixing, arity, regex translation, deep inputs and limits.
use jsonata2rust::{api::Ctx, error::Result, Engine, Scratch, Value};

/// Upper bound for a wall-clock check of `secs` seconds in an optimised build: 10 times that in a
/// debug build, and multiplied by `J2R_TEST_TIME_SCALE` (a whole number, default 1) for slow or
/// shared machines. The checks catch work that does not stop (a missing limit poll, quadratic
/// behaviour), which takes far longer than any of these bounds.
fn time_bound(secs: u64) -> std::time::Duration {
    let scale: u64 = std::env::var("J2R_TEST_TIME_SCALE").ok().and_then(|s| s.parse().ok()).unwrap_or(1).max(1);
    std::time::Duration::from_secs(secs * scale * if cfg!(debug_assertions) { 10 } else { 1 })
}

fn run(e: &Engine, expr: &str) -> String {
    let ex = e.compile(expr).unwrap();
    match ex.evaluate_json("{}") {
        Ok(s) => s,
        Err(err) => format!("ERR {}", err.code),
    }
}

#[test]
fn replace_and_split_do_not_panic_on_odd_offsets() {
    let e = Engine::new();
    // non-ASCII whitespace after `$` used to land inside a character
    let _ = run(&e, "$replace('abcdefghijk', /(a)(b)(c)(d)(e)(f)(g)(h)(i)(j)/, '$\u{a0}1')");
    // a custom matcher reporting offsets that do not fit the subject
    let _ = run(&e, "$replace('é', function($s){{'match':'x','start':0,'end':0,'groups':[]}}, 'y')");
    let _ = run(&e, "$split('é', function($s){{'match':'xxxxxxx','start':0,'end':99,'groups':[]}})");
}

#[test]
fn regex_translation_matches_js() {
    let e = Engine::new();
    assert_eq!(run(&e, r"$match('a<b', /a\<b/).match"), r#""a<b""#);
    assert_eq!(run(&e, r"$match('#', /[!--]/).match"), r##""#""##);
    assert_eq!(run(&e, r"$match('-', /[-a]/).match"), r#""-""#);
}

#[test]
fn document_from_another_engine_is_rejected() {
    let (a, b) = (Engine::new(), Engine::new());
    let doc = a.parse_json(r#"{"name":"n","price":5}"#).unwrap();
    let ex = b.compile("price").unwrap();
    let mut sc = Scratch::new();
    let err = ex.evaluate(&doc, &mut sc).unwrap_err();
    assert_eq!(err.code, "D1040");
}

fn add<'a>(_c: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(Value::Number(a[0].as_f64().unwrap() + a[1].as_f64().unwrap()))
}

#[test]
fn registered_function_arity_comes_from_signature() {
    let e = Engine::new();
    e.register_function("add", "<nn:n>", add).unwrap();
    assert_eq!(run(&e, "$reduce([1,2,3], $add)"), "6");
}

// ---- native stack safety (nothing here may abort the process) ----

fn on_thread<F: FnOnce() + Send + 'static>(kib: usize, f: F) {
    std::thread::Builder::new().stack_size(kib * 1024).spawn(f).unwrap().join().unwrap();
}

#[test]
fn deeply_nested_expressions_are_rejected_not_fatal() {
    for kib in [512usize, 2048, 8192] {
        on_thread(kib, move || {
            let e = Engine::new();
            for n in [10usize, 300, 399, 400, 5_000, 100_000] {
                let src = format!("{}1{}", "(".repeat(n), ")".repeat(n));
                match e.compile(&src) {
                    Ok(ex) => {
                        let _ = ex.evaluate_json("{}");
                    }
                    Err(err) => assert!(err.code == "S0218" || n >= 300, "{n}: {}", err.code),
                }
                let src = format!("{}1", "-".repeat(n));
                let _ = e.compile(&src).map(|ex| ex.evaluate_json("{}"));
                let src = format!("{}1", "[".repeat(n)) + &"]".repeat(n);
                let _ = e.compile(&src).map(|ex| ex.evaluate_json("{}"));
                let src = format!("{}1{}", "function($a){".repeat(n), "}".repeat(n));
                let _ = e.compile(&src).map(|ex| ex.evaluate_json("{}"));
                let src = format!("1{}", "+1".repeat(n));
                let _ = e.compile(&src).map(|ex| ex.evaluate_json("{}"));
                let src = format!("a{}", ".b".repeat(n));
                let _ = e.compile(&src).map(|ex| ex.evaluate_json("{}"));
            }
        });
    }
}

#[test]
fn deep_values_built_at_run_time_do_not_overflow() {
    on_thread(2048, || {
        let e = Engine::new();
        let build = "$reduce([1..200000], function($a,$x){{'n':$a}}, {})";
        for tail in ["", " = $o", ".n", " ~> $clone()", " ~> $string()"] {
            let src = format!("($o := {build}; $o{tail})");
            let ex = e.compile(&src).unwrap();
            let r = ex.evaluate_json("{}");
            assert!(r.is_ok() || r.unwrap_err().code == "D1011", "{tail}");
        }
        let arrs = "$reduce([1..200000], function($a,$x){[$a]}, [])";
        for tail in ["", " = $o", "~> $count()", " ~> $string()"] {
            let src = format!("($o := {arrs}; $o{tail})");
            let ex = e.compile(&src).unwrap();
            let r = ex.evaluate_json("{}");
            assert!(r.is_ok() || r.unwrap_err().code == "D1011", "{tail}");
        }
        let ex = e.compile("**").unwrap();
        let _ = ex.evaluate_json("{}");
    });
}

/// `[[$a]]` really nests (`[$a]` flattens `$a`), and truthiness, field steps and
/// predicates walk nested arrays recursively.
#[test]
fn deep_nested_arrays_do_not_overflow_in_truthiness_or_lookups() {
    on_thread(2048, || {
        let e = Engine::new();
        let arrs = "$reduce([1..200000], function($a,$x){[[$a]]}, [])";
        // the build really produces a deep value (checked on a small depth)
        assert_eq!(run(&e, "$reduce([1..3], function($a,$x){[[$a]]}, [])"), "[[[[]]]]");
        for tail in [
            "",
            " ? 1 : 2",
            ".x",
            " ~> $boolean()",
            "[0]",
            "[x]",
            " and true",
            " = $o",
            " ~> $string()",
            " ~> $count()",
            " ~> $exists()",
            " ~> $not()",
            ".*",
            ".**",
            " ~> $distinct()",
            " ~> $reverse()",
            " ~> $keys()",
            " ~> $lookup('x')",
            " ~> $spread()",
            " ~> $sort()",
            " ~> $append([1])",
            " ~> $shuffle()",
            " ~> $zip([1])",
            " ~> $type()",
            " ~> $sum()",
            " ~> $max()",
            " ~> $join()",
            " ~> $each(function($v){$v})",
            " ~> $map(function($v){$v})",
            " ~> $filter(function($v){$v})",
            " ~> $merge()",
            " ~> $clone()",
            ".{'a': $}",
            "{'a': $}",
            "@$v.x",
            "#$i.x",
            "^($)",
        ] {
            let src = format!("($o := {arrs}; $o{tail})");
            let ex = e.compile(&src).unwrap();
            let r = ex.evaluate_json("{}");
            assert!(
                r.is_ok()
                    || r.as_ref().unwrap_err().code.starts_with('D')
                    || r.as_ref().unwrap_err().code.starts_with('T'),
                "{tail}: {r:?}"
            );
        }
        // function values nested at run time: partial applications of partial applications and
        // compositions of compositions
        for src in [
            "($p := $reduce([1..200000], function($a,$x){ {'f': ($a.f)(?)} }, {'f': $string}).f; $p(1))",
            "($c := $reduce([1..200000], function($a,$x){ {'f': $a.f ~> $string} }, {'f': $string}).f; $c(1))",
        ] {
            let ex = e.compile(src).unwrap();
            let r = ex.evaluate_json("{}");
            assert!(r.is_ok() || r.as_ref().unwrap_err().code == "D1011", "{src}: {r:?}");
        }
        // the same builds, shallow, really nest
        assert_eq!(
            run(&e, "($p := $reduce([1..3], function($a,$x){ {'f': ($a.f)(?)} }, {'f': $string}).f; $p(1))"),
            "\"1\""
        );
        assert_eq!(
            run(&e, "($c := $reduce([1..3], function($a,$x){ {'f': $a.f ~> $uppercase} }, {'f': $string}).f; $c('a'))"),
            "\"A\""
        );
    });
}

/// A deep `serde_json` value built by the caller (serde_json's own parser stops at
/// 128 levels, but a tree can be built in code) is walked without overflowing either.
#[test]
fn deep_caller_built_serde_value_does_not_overflow() {
    on_thread(2048, || {
        let mut v = serde_json::Value::Array(vec![]);
        for _ in 0..200_000 {
            v = serde_json::Value::Array(vec![v]);
        }
        let e = Engine::new();
        for src in
            ["$ ? 1 : 2", "$.x", "$boolean($)", "$keys($)", "$lookup($, 'x')", "$spread($)", "$ = $", "$string($)"]
        {
            let ex = e.compile(src).unwrap();
            let mut sc = Scratch::new();
            let r = ex.evaluate_serde(&v, &mut sc).map(|v| v.to_json_string());
            match r {
                Ok(Ok(_)) => {}
                Ok(Err(err)) | Err(err) => assert_eq!(err.code, "D1011", "{src}"),
            }
        }
        // serde_json drops recursively; a 200 000-deep tree would overflow on drop
        std::mem::forget(v);
    });
}

#[test]
fn eval_of_data_supplied_expression_is_safe() {
    on_thread(2048, || {
        let e = Engine::new();
        let ex = e.compile("$eval(src)").unwrap();
        let src = format!("{}1{}", "(".repeat(100_000), ")".repeat(100_000));
        let json = serde_json::json!({ "src": src }).to_string();
        let r = ex.evaluate_json(&json);
        assert!(r.is_err());
    });
}

// ---- resource limits ----

use jsonata2rust::{CompileOptions, Limits};

fn run_with(e: &Engine, expr: &str, limits: Limits) -> Result<String> {
    e.compile_with(expr, CompileOptions::default().with_limits(limits))?.evaluate_json("{}")
}

#[test]
fn eval_cache_does_not_leak_limits_between_callers() {
    let e = Engine::new();
    let src = "$eval('($f := function($n){$n = 0 ? 0 : 1 + $f($n - 1)}; $f(500))')";
    // warm the cache without limits, then run the same text under a tight limit
    assert!(run_with(&e, src, Limits::default()).is_ok());
    let tight = Limits::new().with_max_depth(50);
    assert!(run_with(&e, src, tight).is_err(), "cached unlimited code must not serve a limited caller");
}

#[test]
fn arena_limit_is_checked_beyond_lambda_calls() {
    let e = Engine::new();
    let l = Limits::new().with_max_arena_bytes(1 << 20);
    let r = run_with(&e, "$count([1..3000].[1..3000].[1..3]) + $count([1..3000].[1..3000])", l);
    assert_eq!(r.unwrap_err().code, "D1014");
}

#[test]
fn degenerate_numbers_and_widths_do_not_hang_or_exhaust_memory() {
    let e = Engine::new();
    let ex = e.compile("$formatNumber(x, '0.0e0')").unwrap();
    let _ = ex.evaluate_json(r#"{"x": 1e400}"#);
    let r = e.compile("$fromMillis(0, '[Y,10000000000]')").map(|x| x.evaluate_json("{}"));
    assert!(matches!(r, Ok(Err(_)) | Err(_)));
}

#[test]
fn eval_does_not_keep_the_engine_alive() {
    let e = Engine::new();
    let w = jsonata2rust::__private::engine_liveness(&e);
    {
        let ex = e.compile("$eval(\"{'a': 1}\")").unwrap();
        assert_eq!(ex.evaluate_json("{}").unwrap(), r#"{"a":1}"#);
    }
    drop(e);
    assert!(w.upgrade().is_none(), "engine leaked through the $eval cache");
}

fn always_null<'a>(_c: &mut Ctx<'a>, _a: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(Value::Null)
}

/// The fused aggregates and the group-by fast path pick their built-in by identity,
/// so a native registered on the engine under a built-in's name is always the one called.
#[test]
fn registered_natives_named_like_fused_builtins_are_called() {
    let e = Engine::new();
    for name in ["sum", "count", "exists", "max", "min", "average"] {
        e.register_function(name, "", always_null).unwrap();
    }
    let input = r#"{"a":[{"b":1},{"b":2}],"items":[{"n":1,"s":"x"},{"n":3,"s":"y"}]}"#;
    for expr in [
        "$sum(a.b)",
        "$count(a.b)",
        "$max(a.b)",
        "$min(a.b)",
        "$average(a.b)",
        "$count(items[n > 1])",
        "$exists(items[n > 1])",
        "items{s: $sum(n)}",
        "items{s: {\"t\": $sum(n), \"c\": $count($)}}",
    ] {
        let fast = e.compile(expr).unwrap().evaluate_json(input).unwrap();
        let reference = e.compile_reference(expr).unwrap().evaluate_json(input).unwrap();
        assert_eq!(fast, reference, "{expr}");
        assert!(fast.contains("null"), "{expr}: {fast}");
    }
}

fn zero<'a>(_c: &mut Ctx<'a>, _a: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(Value::Number(0.0))
}

/// A registered `$exists` returning a number is a positional predicate, not a boolean one.
#[test]
fn registered_native_named_like_boolean_builtin_in_predicate() {
    let e = Engine::new();
    e.register_function("exists", "", zero).unwrap();
    let input = r#"{"items":[{"n":1},{"n":3},{"n":5}]}"#;
    for expr in ["items[$exists(n)]", "$count(items[$exists(n)])", "items[$exists(n)].n"] {
        let fast = e.compile(expr).unwrap().evaluate_json(input).unwrap();
        let reference = e.compile_reference(expr).unwrap().evaluate_json(input).unwrap();
        assert_eq!(fast, reference, "{expr}");
    }
}

// ---- compiler / evaluator ----

/// Result of `expr` on `input` as JSON text, `"undefined"`, or `ERR <code>`; the fast code, the
/// reference closures and a compile with limits must agree.
fn ev(e: &Engine, expr: &str, input: &str) -> String {
    fn one(r: Result<jsonata2rust::Expression>, input: &str) -> String {
        match r.and_then(|x| x.evaluate_json(input)) {
            Ok(s) if s.is_empty() => "undefined".to_string(),
            Ok(s) => s,
            Err(err) => format!("ERR {}", err.code),
        }
    }
    let fast = one(e.compile(expr), input);
    let reference = one(e.compile_reference(expr), input);
    assert_eq!(fast, reference, "fast vs reference: {expr}");
    let lim = Limits::new().with_max_depth(10_000);
    let limited = one(e.compile_with(expr, CompileOptions::default().with_limits(lim)), input);
    assert_eq!(fast, limited, "fast vs limits: {expr}");
    fast
}

/// An order-by that is the first tuple step evaluates its terms in the tuple scope.
#[test]
fn sort_as_first_tuple_step_sees_variables_and_builtins() {
    let e = Engine::new();
    let items = r#"{"items":[{"v":"2"},{"v":"1"}]}"#;
    assert_eq!(ev(&e, "items^($number(v))#$i.v", items), r#"["1","2"]"#);
    let nums = r#"{"items":[{"v":2},{"v":1},{"v":3}],"k":1}"#;
    assert_eq!(ev(&e, "($m := 2; items^(v * $m)#$i.v)", nums), "[1,2,3]");
    assert_eq!(ev(&e, "items^($$.k)#$i.v", nums), "[2,1,3]");
    assert_eq!(ev(&e, r#"items^(>v)#$i.{"v":v,"i":$i}"#, nums), r#"[{"v":3,"i":0},{"v":2,"i":1},{"v":1,"i":2}]"#);
    assert_eq!(ev(&e, "($f := function($m){ items^(v * $m)#$i.[v, $i] }; $f(-1))", nums), "[3,0,2,1,1,2]");
    assert_eq!(ev(&e, "items^($string(v))#$i.v", nums), "[1,2,3]");
}

/// Group-by of a tuple-mode path whose value-mode prefix yields nothing.
#[test]
fn group_on_empty_tuple_path_uses_the_tuple_scope() {
    let e = Engine::new();
    assert_eq!(ev(&e, r#"missing.b@$x{"n": $count($)}"#, "{}"), r#"{"n":0}"#);
    assert_eq!(ev(&e, r#"missing.b@$x{"a": $$}"#, "{}"), r#"{"a":{}}"#);
    assert_eq!(ev(&e, r#"($v := "k"; missing.b@$x{ $v: 1 })"#, "{}"), r#"{"k":1}"#);
    assert_eq!(ev(&e, r#"($f := function($v){ missing#$i{ $v: $count($) } }; $f("k"))"#, "{}"), "{}");
}

static TICKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn tick<'a>(_c: &mut Ctx<'a>, _a: &[Value<'a>]) -> Result<Value<'a>> {
    TICKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(Value::Number(1.0))
}

/// A tail call of a built-in evaluates its arguments once (no exponential recursion).
#[test]
fn tail_called_builtin_evaluates_arguments_once() {
    let e = Engine::new();
    e.register_function("tick", "", tick).unwrap();
    for (body, expect) in [
        ("$string($f($n - 1))", r#""1""#),
        ("$substring($string($f($n - 1)), 0)", r#""1""#),
        ("$join([$string($f($n - 1))])", r#""1""#),
        ("$count($f($n - 1))", "1"),
        ("$round($f($n - 1))", "1"),
        ("$sum($f($n - 1))", "1"),
    ] {
        let src = format!("($f := function($n){{ $n = 0 ? $tick() : {body} }}; $f(20))");
        let ex = e.compile(&src).unwrap();
        TICKS.store(0, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(ex.evaluate_json("{}").unwrap(), expect, "{src}");
        assert_eq!(TICKS.load(std::sync::atomic::Ordering::SeqCst), 1, "{src}");
    }
    assert_eq!(ev(&e, r#"($f := function($n){ $n = 0 ? "" : $string($f($n - 1)) }; $f(40))"#, "{}"), r#""""#);
}

/// `$eval` reached through a tail call, a variable, a partial, `~>` or a higher-order function
/// sees a well-defined scope, never one left behind by an earlier `$eval` call.
#[test]
fn eval_not_called_directly_has_a_defined_scope() {
    let e = Engine::new();
    let a5 = r#"{"a":5}"#;
    assert_eq!(ev(&e, r#"($calc := function($e){ $eval($e) }; $calc("a"))"#, a5), "5");
    assert_eq!(ev(&e, r#"($z := 4; $calc := function($e){ $eval($e) }; $calc("$z"))"#, a5), "4");
    assert_eq!(ev(&e, r#"($y := 2; $g := function(){ $eval("$y") }; $g())"#, "{}"), "2");
    assert_eq!(ev(&e, r#"($calc := function($e){ $eval($e, {"a": 9}) }; $calc("a"))"#, a5), "9");
    assert_eq!(ev(&e, r#"($y := 2; $map(["$y"], $eval))"#, "{}"), "2");
    assert_eq!(ev(&e, r#"($y := 2; $a := $eval("1"); $map(["$y"], $eval))"#, "{}"), "2");
    assert_eq!(ev(&e, r#"$map(["$"], $eval)"#, a5), "0");
    assert_eq!(ev(&e, r#"($e := $eval; $e("a"))"#, a5), "5");
    assert_eq!(ev(&e, r#"($y := 1; $e := $eval; $e("$y"))"#, "{}"), "1");
    assert_eq!(ev(&e, r#"($y := 1; $e := $eval(?, {"b": 2}); $e("$y + b"))"#, "{}"), "3");
    assert_eq!(ev(&e, r#"($y := 1; "$y" ~> $eval)"#, "{}"), "1");
    assert_eq!(ev(&e, r#"($y := 2; $e := $eval; ["$y"] ~> $map($e))"#, "{}"), "2");
    // lexical scope (jsonata 2.x answers 2 here: its trampoline applies a tail-called `$eval` in the
    // environment of the outermost call site, see the fix log)
    assert_eq!(
        ev(&e, r#"($y := 2; $f := function(){ ($y := 3; $map(["$y"], function($s){ $eval($s) })) }; $f())"#, "{}"),
        "3"
    );
    // the answer does not depend on which `$eval` ran before
    let ex = e.compile(r#"[$eval("$x"), ($x := 7; $map(["$x"], $eval)), $map(["$x"], $eval)]"#).unwrap();
    assert_eq!(ex.evaluate_json("{}").unwrap(), "[7]");
}

/// An argument that evaluates to undefined is bound, not a `?` placeholder.
#[test]
fn partial_application_binds_undefined_arguments() {
    let e = Engine::new();
    let f = r#"$f := function($a,$b){ $string($a) & "|" & $string($b) }"#;
    assert_eq!(ev(&e, &format!(r#"({f}; $g := $f($nothing, ?); $g("X"))"#), "{}"), r#""|X""#);
    assert_eq!(ev(&e, &format!(r#"({f}; $map([1], $f($nothing, ?)))"#), "{}"), r#""|1""#);
    let f3 = r#"$f := function($a,$b,$c){ $string($a) & "|" & $string($b) & "|" & $string($c) }"#;
    assert_eq!(ev(&e, &format!("({f3}; $g := $f(?, $nothing, ?); $g(1, 2))"), "{}"), r#""1||2""#);
    assert_eq!(ev(&e, r#"$substring(?, $nothing)("abc")"#, "{}"), r#""abc""#);
    assert_eq!(ev(&e, r#"($s := $substring(?, $nothing); $s("abc", 1))"#, "{}"), r#""abc""#);
}

/// An expression compiled on a big stack and evaluated on a small one fails cleanly.
#[test]
fn deep_nesting_evaluated_on_a_small_stack_is_not_fatal() {
    let e = Engine::new();
    let shapes: Vec<fn(usize) -> String> = vec![
        |n| format!("{}1{}", "$string(".repeat(n), ")".repeat(n)),
        |n| format!("{}1{}", "[".repeat(n), "]".repeat(n)),
        |n| format!("{}1{}", "(true ? ".repeat(n), " : 0)".repeat(n)),
        |n| format!("{}1{}", "($a := ".repeat(n), "; $a)".repeat(n)),
        |n| format!("{}a{}", "{\"a\": ".repeat(n), "}".repeat(n)),
        |n| format!("{}x{}", "a.(".repeat(n), ")".repeat(n)),
    ];
    // compile on a big stack, each shape as deep as the parser's nesting limit allows
    let exprs = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            shapes
                .iter()
                .filter_map(|mk| [390usize, 300, 190, 130, 95].iter().find_map(|&n| e.compile(&mk(n)).ok()))
                .collect::<Vec<_>>()
        })
        .unwrap()
        .join()
        .unwrap();
    assert_eq!(exprs.len(), 6, "every shape compiles on a big stack");
    let exprs = std::sync::Arc::new(exprs);
    for kib in [256usize, 512, 1024] {
        let exprs = exprs.clone();
        on_thread(kib, move || {
            for ex in exprs.iter() {
                if let Err(err) = ex.evaluate_json(r#"{"a":{"a":1}}"#) {
                    assert_eq!(err.code, "D1011");
                }
            }
        });
    }
}

/// The arena limit stops a single big allocation before it is made.
#[test]
fn arena_limit_is_checked_before_big_allocations() {
    let e = Engine::new();
    let limit = 4 << 20;
    let opts = CompileOptions::default().with_limits(Limits::new().with_max_arena_bytes(limit));
    for src in ["[1..9999999]", "$count([1..9999999])", "$pad(\"\", 50000000)", "$pad(\"x\", -50000000, \"ab\")"] {
        let ex = e.compile_with(src, opts).unwrap();
        let doc = e.parse_json("{}").unwrap();
        let mut sc = Scratch::new();
        let err = ex.evaluate(&doc, &mut sc).unwrap_err();
        assert_eq!(err.code, "D1014", "{src}");
        assert!(sc.allocated_bytes() < 4 * limit, "{src}: {} bytes", sc.allocated_bytes());
    }
}

/// Transform validates the delete clause for non-object matches too.
#[test]
fn transform_delete_is_validated_for_every_match() {
    let e = Engine::new();
    let input = r#"{"items":[{"price":1},{"price":2}]}"#;
    assert_eq!(ev(&e, "$ ~> |items.price|{}, [1]|", input), "ERR T2012");
    assert_eq!(ev(&e, "$ ~> |items|{}, [1]|", input), "ERR T2012");
    assert_eq!(ev(&e, r#"$ ~> |items.price|{}, ["x"]|"#, input), input);
}

/// `&` chains evaluate the first two operands before converting either, like nested `&`.
#[test]
fn concat_chain_error_order_and_position() {
    let e = Engine::new();
    assert_eq!(ev(&e, r#"(1/0) & $error("e") & "z""#, "{}"), "ERR D3137");
    assert_eq!(ev(&e, r#"(1/0) & "x" & $error("boom")"#, "{}"), "ERR D3001");
    for (src, pos) in [
        (r#"($n := 1/0; $n & "b" & "z")"#, 16),
        (r#"($n := 1/0; "a" & $n & "z")"#, 17),
        (r#"($n := 1/0; "a" & "b" & $n & "c")"#, 23),
    ] {
        let err = e.compile(src).unwrap().evaluate_json("{}").unwrap_err();
        assert_eq!((err.code.as_str(), err.position), ("D3001", pos), "{src}");
    }
}

/// Errors from a tail-called function carry the position of the tail call.
#[test]
fn tail_call_errors_have_the_tail_call_position() {
    let e = Engine::new();
    let src = r#"($f := function($x){ $uppercase($x) }; $f(1))"#;
    let err = e.compile(src).unwrap().evaluate_json("{}").unwrap_err();
    assert_eq!(err.code, "T0410");
    let inner = src.find("$uppercase").unwrap();
    assert!(err.position > inner && err.position <= inner + "$uppercase(".len(), "position {}", err.position);
}

/// A regex literal on the left of `~>` is a function: the result is a composition.
#[test]
fn regex_on_the_left_of_chain_composes() {
    let e = Engine::new();
    assert_eq!(ev(&e, "$type(/a/ ~> $string)", "{}"), r#""function""#);
    assert_eq!(ev(&e, r#"($f := /b/ ~> function($m){ $m.match }; $f("abc"))"#, "{}"), r#""b""#);
}

/// NaN in an array predicate makes it a boolean, not a list of indexes (checked against
/// jsonata 2.x: `isArrayOfNumbers` uses `isNumeric`).
#[test]
fn numeric_array_predicates_follow_is_numeric() {
    let e = Engine::new();
    assert_eq!(ev(&e, "[1,2,3][[0/0]]", "{}"), "undefined");
    assert_eq!(ev(&e, "[1,2,3][[1, 0/0]]", "{}"), "[1,2,3]");
    assert_eq!(ev(&e, "[1,2,3][[1, 2]]", "{}"), "[2,3]");
}

/// A built-in rebound by the caller is seen inside `$eval` even when the main expression does
/// not name it, and natives registered after an `$eval` text was cached are picked up.
#[test]
fn eval_sees_caller_bindings_and_new_natives() {
    let e = Engine::new();
    let ex = e.compile(r#"$eval("$sum([1,2])")"#).unwrap();
    let doc = e.parse_json("{}").unwrap();
    let mut b = ex.bindings();
    b.set_function("sum", &ALWAYS_NULL);
    let mut sc = Scratch::new();
    assert!(matches!(ex.evaluate_with(&doc, &b, &mut sc).unwrap(), Value::Null));
    assert_eq!(ex.evaluate_json("{}").unwrap(), "3");
    let ex2 = e.compile(r#"$eval("$later()")"#).unwrap();
    assert_eq!(ex2.evaluate_json("{}").unwrap_err().code, "D3121");
    e.register_function("later", "", zero).unwrap();
    assert_eq!(ex2.evaluate_json("{}").unwrap(), "0");
}

static ALWAYS_NULL: jsonata2rust::runtime::value::NativeFn =
    jsonata2rust::runtime::value::NativeFn { name: "sum", min_args: 0, max_args: 255, call: always_null };

/// Nested paths, object constructors and fused `$count` filters were
/// compiled twice per level (fast and generic code), so compile time doubled with every level.
#[test]
fn nested_constructs_compile_in_linear_time() {
    let e = Engine::new();
    let n = 200;
    for src in [
        format!("{}x{}", "a.(".repeat(n), ")".repeat(n)),
        format!("{}1{}", "{\"a\": ".repeat(n), "}".repeat(n)),
        format!("{}1{}", "$count(a[$count(b[".repeat(n / 2), "])])".repeat(n / 2)),
    ] {
        let t = std::time::Instant::now();
        let ex = e.compile(&src);
        assert!(t.elapsed() < time_bound(5), "{:?} for {}...", t.elapsed(), &src[..20]);
        if let Ok(ex) = ex {
            let _ = ex.evaluate_json(r#"{"a":[{"b":[1]}]}"#);
        }
    }
}

// ---- value layer, public API ----

/// Evaluations on a stack the OS does not report for the thread (a coroutine) use the
/// fallback budget or the declared bounds, so the guards neither fire at once nor never.
#[test]
fn stack_guard_follows_the_stack_in_use() {
    on_thread(4096, || {
        let e = Engine::new();
        let ex = e.compile("[1,[2,[3]]] ~> $string()").unwrap();
        assert_eq!(ex.evaluate_json("{}").unwrap(), "\"[1,[2,[3]]]\"");
        // declared bounds above the current position: every check sees an exhausted stack
        let marker = 0u8;
        let here = &marker as *const u8 as usize;
        // SAFETY: bounds *above* the real position only make the guards fire early (narrower
        // than the real stack), never let code run past the real stack
        unsafe { jsonata2rust::set_thread_stack_bounds(Some((here + (1 << 20), here + (2 << 20)))) };
        let r = ex.evaluate_json("{}");
        assert_eq!(r.unwrap_err().code, "D1011");
        // back to detection
        // SAFETY: back to detection
        unsafe { jsonata2rust::set_thread_stack_bounds(None) };
        assert_eq!(ex.evaluate_json("{}").unwrap(), "\"[1,[2,[3]]]\"");
        let deep = "($f := function($n){ $n = 0 ? 0 : 1 + $f($n - 1) }; $f(100000))";
        let r = e.compile(deep).unwrap().evaluate_json("{}");
        assert_eq!(r.unwrap_err().code, "D1011");
    });
}

/// `try_deep_equal` reports the stack running out instead of answering `false`.
#[test]
fn try_deep_equal_reports_deep_values() {
    on_thread(2048, || {
        let mut v = serde_json::Value::Null;
        for _ in 0..200_000 {
            v = serde_json::Value::Array(vec![v]);
        }
        let arena = jsonata2rust::runtime::Arena::new();
        let a = Value::from_serde(&arena, &v);
        assert_eq!(a.try_deep_equal(a).unwrap_err().code, "D1011");
        let small = serde_json::json!([1, {"a": [2]}]);
        let b = Value::from_serde(&arena, &small);
        assert!(b.try_deep_equal(b).unwrap());
        std::mem::forget(v);
    });
}

/// A `$eval` cached before `register_function` replaced a native sees the new one.
#[test]
fn eval_cache_sees_reregistered_natives() {
    fn one<'a>(_c: &mut Ctx<'a>, _a: &[Value<'a>]) -> Result<Value<'a>> {
        Ok(Value::Number(1.0))
    }
    fn two<'a>(_c: &mut Ctx<'a>, _a: &[Value<'a>]) -> Result<Value<'a>> {
        Ok(Value::Number(2.0))
    }
    let e = Engine::new();
    e.register_function("f", "", one).unwrap();
    let ex = e.compile("$eval('$f()')").unwrap();
    assert_eq!(ex.evaluate_json("{}").unwrap(), "1");
    e.register_function("f", "", two).unwrap();
    assert_eq!(ex.evaluate_json("{}").unwrap(), "2");
}

/// Concurrent registration of the same function (check and insert under one lock).
#[test]
fn register_function_is_atomic() {
    let e = Engine::new();
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| e.register_function("add", "<nn:n>", add).unwrap());
        }
    });
    assert_eq!(run(&e, "$add(1, 2)"), "3");
}

/// `Bindings::set` accepts the name with or without `$`; setting again replaces it.
#[test]
fn bindings_accept_a_leading_dollar() {
    let e = Engine::new();
    let ex = e.compile("$rate * 2 + $extra").unwrap();
    let doc = e.parse_json("{}").unwrap();
    let mut b = ex.bindings();
    b.set("$rate", &serde_json::json!(3)).unwrap();
    b.set("extra", &serde_json::json!(100)).unwrap();
    b.set("rate", &serde_json::json!(5)).unwrap();
    b.set("$unused1", &serde_json::json!(0)).unwrap();
    b.set("unused2", &serde_json::json!(0)).unwrap();
    assert_eq!(b.len(), 4);
    let mut sc = Scratch::new();
    assert_eq!(ex.evaluate_with(&doc, &b, &mut sc).unwrap().as_f64(), Some(110.0));
    // names only known to `$eval` code are bound too
    let ev = e.compile("$eval('$unused2 + $unused1 + $rate')").unwrap();
    assert_eq!(ev.evaluate_with(&doc, &b, &mut sc).unwrap().as_f64(), Some(5.0));
}

/// Absurd indentation is clamped as `JSON.stringify` clamps it (10).
#[test]
fn json_indent_is_clamped() {
    let e = Engine::new();
    let doc = e.parse_json(r#"{"a":[1]}"#).unwrap();
    let ex = e.compile("$").unwrap();
    let mut sc = Scratch::new();
    let v = ex.evaluate(&doc, &mut sc).unwrap();
    let huge = v.to_json_string_opts(jsonata2rust::JsonOptions::default().with_indent(usize::MAX)).unwrap();
    let ten = v.to_json_string_opts(jsonata2rust::JsonOptions::default().with_indent(10)).unwrap();
    assert_eq!(huge, ten);
}

/// The public types are debuggable and `Value` matches need a wildcard arm.
#[test]
fn public_types_have_debug() {
    let e = Engine::new();
    let ex = e.compile("a").unwrap();
    let s = format!("{e:?} {ex:?} {:?} {:?}", Scratch::new(), ex.bindings());
    assert!(s.contains("Expression"));
    let doc = e.parse_json(r#"{"a":{"x":1,"y":2}}"#).unwrap();
    let mut sc = Scratch::new();
    let v = ex.evaluate(&doc, &mut sc).unwrap();
    let it = v.object_iter(sc_arena_dummy());
    assert_eq!(it.len(), 2);
    #[allow(unreachable_patterns)]
    let kind = match v {
        Value::Object(_) => "object",
        _ => "other",
    };
    assert_eq!(kind, "object");
}

fn sc_arena_dummy() -> &'static jsonata2rust::runtime::Arena {
    Box::leak(Box::new(jsonata2rust::runtime::Arena::new()))
}

// ---- built-ins ----
// Expected values come from the reference implementation (jsonata.js run with node).

/// A class escape next to `-` inside `[...]` makes the `-` a literal (JS Annex B).
#[test]
fn regex_class_escape_next_to_dash_is_a_literal() {
    let e = Engine::new();
    let email = r#"$match("john.doe-x@mail.com", /^[\w-\.]+@([\w-]+\.)+[\w-]{2,4}$/).match"#;
    assert_eq!(ev(&e, email, "{}"), r#""john.doe-x@mail.com""#);
    for (expr, want) in [
        (r#"$contains("a-b", /^[\w-z]+$/)"#, "true"),
        (r#"$contains("a`b", /^[\w-z]+$/)"#, "false"),
        (r#"$contains("a-.", /^[\w-.]+$/)"#, "true"),
        (r#"$contains(" -x", /^[\s-x]+$/)"#, "true"),
        (r#"$contains("x-a_", /^[x-\w]+$/)"#, "true"),
        (r#"$contains("a-5", /^[a-\d]+$/)"#, "true"),
        (r#"$contains("b", /^[a-\d]+$/)"#, "false"),
        (r#"$contains("5-x", /^[\d-x]+$/)"#, "true"),
        (r#"$contains("Q", /^[\D-x]+$/)"#, "true"),
        (r#"$contains("-", /^[\W-x]$/)"#, "true"),
        (r#"$contains("-", /^[\S-x]$/)"#, "true"),
        (r#"$contains("-", /^[\d-\w]$/)"#, "true"),
        (r#"$contains("A", /^[\w-Z]$/i)"#, "true"),
        (r#"$contains("x-", /^[\w-]+$/)"#, "true"),
        (r#"$contains("-", /^[-\w]$/)"#, "true"),
        (r#"$contains("b", /^[^\d-a]$/)"#, "true"),
        (r#"$contains("-", /^[^\d-a]$/)"#, "false"),
        (r#"$contains("5", /^[\d-]$/)"#, "true"),
        (r#"$contains("-", /^[a-]$/)"#, "true"),
        (r#"$contains("^", /^[\^-a]$/)"#, "true"),
        (r#"$contains("_", /^[\^-a]$/)"#, "true"),
        (r#"$split("a1b2c", /\d/)"#, r#"["a","b","c"]"#),
    ] {
        assert_eq!(ev(&e, expr, "{}"), want, "{expr}");
    }
}

/// A range whose start is an escaped `[` stays a range.
#[test]
fn regex_range_from_escaped_bracket() {
    let e = Engine::new();
    assert_eq!(ev(&e, r#"$contains("\\", /[\[-\]]/)"#, "{}"), "true");
    assert_eq!(ev(&e, r#"$contains("-", /[\[-\]]/)"#, "{}"), "false");
}

/// Annex B escapes: back-references only up to the group count, legacy octal, `\8`, `\k`.
#[test]
fn regex_annex_b_escapes() {
    let e = Engine::new();
    for (expr, want) in [
        (r#"$contains("\u0001", /\01/)"#, "true"),
        (r#"$contains("8", /\8/)"#, "true"),
        (r#"$contains("k", /\k/)"#, "true"),
        (r#"$contains("k<a>", /^\k<a>$/)"#, "true"),
        (r#"$contains("\u0001", /[\1]/)"#, "true"),
        (r#"$contains("\n", /\12/)"#, "true"),
        (r#"$contains("\u00012", /^\12$/)"#, "false"),
        (r#"$contains("\u00018", /^\18$/)"#, "true"),
        (r#"$contains("S", /^\123$/)"#, "true"),
        (r#"$contains("\u00ff", /^\377$/)"#, "true"),
        (r#"$contains("\u001f8", /^\378$/)"#, "true"),
        (r#"$contains("\u00040", /^\400$/)"#, "false"),
        (r#"$contains("\u00009", /^\09$/)"#, "true"),
        (r#"$contains("9", /^[\9]$/)"#, "true"),
        (r#"$contains("\u0007", /^[\7]$/)"#, "true"),
        (r#"$match("aa", /(a)\1/).match"#, r#""aa""#),
        (r#"$contains("a\u0001", /^(a)\1$/)"#, "false"),
        (r#"$contains("a\u0002", /^(a)\2$/)"#, "true"),
        (r#"$match("aa", /(?<x>a)\k<x>/).match"#, r#""aa""#),
    ] {
        assert_eq!(ev(&e, expr, "{}"), want, "{expr}");
    }
}

/// With the `m` flag `\r` is a line terminator too.
#[test]
fn regex_multiline_sees_carriage_returns() {
    let e = Engine::new();
    assert_eq!(ev(&e, r#"$match("a\rb", /^b/m).index"#, "{}"), "2");
    assert_eq!(ev(&e, r#"$match("a\r\nb", /^b/m).index"#, "{}"), "3");
    assert_eq!(ev(&e, r#"$contains("a\rb", /a$/m)"#, "{}"), "true");
    // a pattern that needs fancy-regex gets JS's full set of line terminators
    assert_eq!(ev(&e, r#"$contains("a\u2028b", /(?<=\u2028)^b/m)"#, "{}"), "true");
    assert_eq!(ev(&e, r#"$contains("ab", /(?<=a)^b/m)"#, "{}"), "false");
}

/// String results are bounded before they are built (D1015, or D1014 under an arena limit).
#[test]
fn string_results_are_bounded_before_allocation() {
    let e = Engine::new();
    let t = std::time::Instant::now();
    for src in [
        r#"$pad("", 268435455, "😀")"#,
        r#"$pad("x", -1e15)"#,
        r#"$replace($pad("", 100000, "a"), "a", $pad("", 100000, "b"))"#,
        r#"($s := $pad("", 100000, "x"); $join([1..20000].$s))"#,
        r#"$fromMillis(0, '[Y,10000000000]')"#,
    ] {
        // (results built incrementally, `$string` and regex `$replace`, grow up to the cap
        // before they fail: they are tested under an arena limit below, not with 512 MiB here)
        let ex = e.compile(src).unwrap();
        let doc = e.parse_json("{}").unwrap();
        let mut sc = Scratch::new();
        let err = ex.evaluate(&doc, &mut sc).unwrap_err();
        assert_eq!(err.code, "D1015", "{src}");
        assert!(sc.allocated_bytes() < 16 << 20, "{src}: {} bytes", sc.allocated_bytes());
    }
    assert!(t.elapsed() < time_bound(30), "{:?}", t.elapsed());
    // under an arena limit the same calls stop at the limit
    let limit = 4 << 20;
    let opts = CompileOptions::default().with_limits(Limits::new().with_max_arena_bytes(limit));
    for src in [
        r#"$replace($pad("", 1000, "a"), "a", $pad("", 100000, "b"))"#,
        r#"$replace($pad("", 1000, "a"), /a/, $pad("", 100000, "b"))"#,
        r#"($s := $pad("", 10000, "x"); $a := [$s,$s,$s,$s,$s,$s,$s,$s,$s,$s]; $b := [$a,$a,$a,$a,$a,$a,$a,$a,$a,$a];
            $c := [$b,$b,$b,$b,$b,$b,$b,$b,$b,$b]; $string($c))"#,
        r#"($s := $pad("", 10000, "x"); $join([1..2000].$s))"#,
    ] {
        let ex = e.compile_with(src, opts).unwrap();
        let doc = e.parse_json("{}").unwrap();
        let mut sc = Scratch::new();
        let err = ex.evaluate(&doc, &mut sc).unwrap_err();
        assert_eq!(err.code, "D1014", "{src}");
        assert!(sc.allocated_bytes() < 4 * limit, "{src}: {} bytes", sc.allocated_bytes());
    }
    // ordinary sizes are unaffected
    assert_eq!(ev(&e, r#"$pad("x", 5, "ab")"#, "{}"), r#""xabab""#);
    assert_eq!(ev(&e, r#"$pad("x", -5, "😀")"#, "{}"), r#""😀😀😀😀x""#);
    assert_eq!(ev(&e, r#"$length($pad("", 1000000, "é"))"#, "{}"), "1000000");
    assert_eq!(ev(&e, r#"$string([[1,2],{"a":"b"}])"#, "{}"), r#""[[1,2],{\"a\":\"b\"}]""#);
}

/// Native loops poll the time limit (regex match loops, `$distinct` of containers).
#[test]
fn native_loops_poll_the_time_limit() {
    let e = Engine::new();
    let opts = CompileOptions::default().with_limits(Limits::new().with_timeout_ms(100));
    for src in [
        r#"$count($match($pad("", 6000000, "ab"), /(?<=a)b/))"#,
        r#"$count($split($pad("", 6000000, "ab"), /(?<=a)b/))"#,
        r#"$length($replace($pad("", 6000000, "ab"), /(?<=a)b/, "c"))"#,
        r#"$count($distinct([1..30000].[[$]]))"#,
    ] {
        let ex = e.compile_with(src, opts).unwrap();
        let t = std::time::Instant::now();
        let r = ex.evaluate_json("{}");
        assert_eq!(r.unwrap_err().code, "D1012", "{src}");
        assert!(t.elapsed() < time_bound(5), "{src}: {:?}", t.elapsed());
    }
}

/// `$distinct` keeps the reference's deep-equality results and order, and is fast on
/// scalars.
#[test]
fn distinct_matches_the_reference_and_scales() {
    let e = Engine::new();
    let src = r#"$distinct([1, "1", 1, true, null, null, [1], [1], {"a":1}, {"a":1}, 0, -0, false])"#;
    assert_eq!(ev(&e, src, "{}"), r#"[1,"1",true,null,[1],{"a":1},0,false]"#);
    let many = r#"$distinct($append([1..40].$string($ % 7), [1..40].($ % 5)) ~> $append([[1],[1],{"a":1},{"a":1}, null, true, false, true]))"#;
    assert_eq!(ev(&e, many, "{}"), r#"["1","2","3","4","5","6","0",1,2,3,4,0,[1],{"a":1},null,true,false]"#);
    let t = std::time::Instant::now();
    assert_eq!(ev(&e, "$count($distinct([1..200000].($ % 150000)))", "{}"), "150000");
    assert!(t.elapsed() < time_bound(5), "{:?}", t.elapsed());
}

/// `$append` honours `max_sequence` (D2015) like the reference.
#[test]
fn append_honours_the_sequence_limit() {
    let e = Engine::new();
    let lim = Limits::new().with_max_sequence(3);
    assert_eq!(run_with(&e, "$append([1,2],[3,4])", lim).unwrap_err().code, "D2015");
    assert_eq!(run_with(&e, "$append([1,2],3)", lim).unwrap(), "[1,2,3]");
    assert_eq!(run_with(&e, "$append([1,2,3],[4])", Limits::default()).unwrap(), "[1,2,3,4]");
}

/// `$formatBase` gives `Number#toString(radix)` for huge values.
#[test]
fn format_base_matches_v8_for_huge_values() {
    let e = Engine::new();
    for (expr, want) in [
        ("$formatBase(1e21)", r#""1e+21""#),
        ("$formatBase(1e21, 10)", r#""1e+21""#),
        ("$formatBase(123456789012345678901234, 7)", r#""1610260333455442551000000000""#),
        ("$formatBase(2e22, 36)", r#""398umgefno20000""#),
        ("$formatBase(1e20, 3)", r#""220200020122120112010222022122002000000000""#),
        ("$formatBase(-1e25, 5)", r#""-320422202120000000000000000000000000""#),
        ("$formatBase(255, 16)", r#""ff""#),
        ("$formatBase(-0.4, 2)", r#""0""#),
    ] {
        assert_eq!(ev(&e, expr, "{}"), want, "{expr}");
    }
}

/// A real U+FDD0 in data is encoded; a lone surrogate escape still gives D3140.
#[test]
fn url_encoding_of_real_fdd0() {
    let e = Engine::new();
    assert_eq!(ev(&e, "$encodeUrlComponent(s)", r#"{"s":"\uFDD0"}"#), r#""%EF%B7%90""#);
    assert_eq!(ev(&e, "$encodeUrl(s)", r#"{"s":"a\uFDD0"}"#), r#""a%EF%B7%90""#);
    assert_eq!(ev(&e, r#"$encodeUrlComponent("\uD800")"#, "{}"), "ERR D3140");
    assert_eq!(ev(&e, r#"$encodeUrl("a\uDC00b")"#, "{}"), "ERR D3140");
    // inside `$eval` the error is wrapped, as in the reference
    assert_eq!(ev(&e, r#"$eval('$encodeUrl("\\uD800")')"#, "{}"), "ERR D3121");
    // the escape only in the text given to `$eval` (from the input)
    assert_eq!(ev(&e, "$eval(s)", r#"{"s":"$encodeUrl(\"\\uD800\")"}"#), "ERR D3121");
    assert_eq!(ev(&e, "$eval(s)", r#"{"s":"$encodeUrl(\"\uFDD0\")"}"#), r#""%EF%B7%90""#);
}

/// `$toMillis` with a picture gives the same results when its compiled form is reused.
#[test]
fn to_millis_picture_results_are_stable() {
    let e = Engine::new();
    let src = r#"$map(["01/02/2018", "31/12/1999", "x"], function($d){ $toMillis($d, "[D01]/[M01]/[Y0001]") })"#;
    assert_eq!(ev(&e, src, "{}"), "[1517443200000,946598400000]");
    let t = std::time::Instant::now();
    let many = r#"$count([1..20000].$toMillis("0" & ($ % 9 + 1) & "/02/2018", "[D01]/[M01]/[Y0001]"))"#;
    assert_eq!(ev(&e, many, "{}"), "20000");
    assert!(t.elapsed() < time_bound(5), "{:?}", t.elapsed());
}

/// Engine limits use their own documented codes.
#[test]
fn engine_specific_limits_have_their_own_codes() {
    let e = Engine::new();
    assert_eq!(ev(&e, r#"$pad("", 1e9)"#, "{}"), "ERR D1015");
    assert_eq!(ev(&e, r#"$formatInteger(1e7, "I")"#, "{}"), "ERR D1016");
    assert_eq!(ev(&e, r#"$formatInteger(9999999, "I")"#, "{}").len(), 10_007);
    assert_eq!(ev(&e, r#"$fromMillis(0, "[Y,2000000]")"#, "{}"), "ERR D1015");
}

/// Concurrent `$random()` calls never return the same number.
#[test]
fn random_is_unique_across_threads() {
    let e = Engine::new();
    let ex = std::sync::Arc::new(e.compile("[1..5000].$random()").unwrap());
    let all: Vec<f64> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..8)
            .map(|_| {
                let ex = ex.clone();
                s.spawn(move || {
                    let text = ex.evaluate_json("{}").unwrap();
                    serde_json::from_str::<Vec<f64>>(&text).unwrap()
                })
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(all.len(), 40_000);
    let mut bits: Vec<u64> = all.iter().map(|x| x.to_bits()).collect();
    bits.sort_unstable();
    bits.dedup();
    assert_eq!(bits.len(), 40_000, "duplicates among concurrent $random() results");
    assert!(all.iter().all(|x| (0.0..1.0).contains(x)));
    assert_eq!(ev(&e, "$count($shuffle([1..100]))", "{}"), "100");
    assert_eq!(ev(&e, "$sum($shuffle([1..100]))", "{}"), "5050");
}

fn infinity<'a>(_c: &mut Ctx<'a>, _a: &[Value<'a>]) -> Result<Value<'a>> {
    Ok(Value::Number(f64::INFINITY))
}

/// Reference details of custom matchers, non-finite numbers and `$toMillis`.
#[test]
fn builtin_edge_cases_follow_the_reference() {
    let e = Engine::new();
    e.register_function("inf", "", infinity).unwrap();
    for (expr, want) in [
        (r#"$contains("x", function($s){null})"#, "true"),
        (r#"$contains("x", function($s){false})"#, "true"),
        (r#"$contains("x", function($s){undefined})"#, "false"),
        (r#"$type($number("0x1Z"))"#, r#""object""#),
        (r#"$string([$number("0x1Z")])"#, r#""[null]""#),
        ("$boolean([1, $inf()])", "ERR D1001"),
        ("$boolean([[0, [$inf()]]])", "ERR D1001"),
        ("$not([0, [$inf()]])", "ERR D1001"),
        ("$type($inf())", "ERR D1001"),
        (r#"$toMillis("2018-01-01.5") = $toMillis("2018-01-01.5")"#, "false"),
        (r#"$toMillis("2018-01-01+05:00") = $toMillis("2018-01-01+05:00")"#, "false"),
        (r#"$toMillis("2018-01-01T00:00:00+24:00") = $toMillis("2018-01-01T00:00:00+24:00")"#, "false"),
        (r#"$toMillis("2018-01-01T00:00:00+23:59")"#, "1514678460000"),
        (r#"$toMillis("2018-01-01Z")"#, "1514764800000"),
        (r#"$toMillis("2018-01-01T00:00:00.123456Z")"#, "1514764800123"),
        (r#"$toMillis("2018-01-01T00:00:00-0530")"#, "1514784600000"),
        // a day past the end of the month rolls over, as V8's `Date.parse` does; 0 and 32 are NaN
        (r#"$toMillis("2018-02-30")"#, "1519948800000"),
        (r#"$toMillis("2018-02-29")"#, "1519862400000"),
        (r#"$toMillis("2018-04-31")"#, "1525132800000"),
        (r#"$toMillis("2016-02-30")"#, "1456790400000"),
        (r#"$toMillis("2018-02-30T12:00:00Z")"#, "1519992000000"),
        (r#"$toMillis("2018-02-32") = $toMillis("2018-02-32")"#, "false"),
        (r#"$toMillis("2018-02-00") = $toMillis("2018-02-00")"#, "false"),
        (r#"$toMillis("2018-13-01") = $toMillis("2018-13-01")"#, "false"),
    ] {
        assert_eq!(ev(&e, expr, "{}"), want, "{expr}");
    }
}

/// Characters outside the Basic Multilingual Plane (emoji) are whole characters for `$split`
/// with an empty separator and for regex `.`, where jsonata-js works on UTF-16 code units and
/// splits them into two lone surrogates (docs/design.md, deviations). `$length` and `$substring`
/// count code points in both.
#[test]
fn astral_characters_stay_whole() {
    let e = Engine::new();
    for (expr, want) in [
        (r#"$split("a😀b", "")"#, r#"["a","😀","b"]"#),
        (r#"$count($match("😀", /./))"#, "1"),
        (r#"$match("x😀y", /./).match"#, r#"["x","😀","y"]"#),
        (r#"$match("😀", /./).index"#, "0"),
        (r#"$replace("😀", /./, "-")"#, r#""-""#),
        (r#"$length("a😀b")"#, "3"),
        (r#"$substring("a😀b", 1, 1)"#, r#""😀""#),
    ] {
        assert_eq!(ev(&e, expr, "{}"), want, "{expr}");
    }
}

/// The linear grouping insertion of `$formatNumber` gives the reference's text, quirks
/// included (irregular groups past the start of a short number).
#[test]
fn format_number_grouping_matches_the_reference() {
    let e = Engine::new();
    for (value, picture, want) in [
        ("1234567890.12345", "#,##0.00", "1,234,567,890.12"),
        ("12", "#,##0.00", "12.00"),
        ("1234567890", "#,###,##0", "1,234,567,890"),
        ("1234567890", "#,##,##0", "12345,67,890"),
        ("12", "#,##,##0", ",,12"),
        ("1234567", "000,000,000", "001,234,567"),
        ("0.123456789", "0.000,000,000", "0.123,456789"),
        ("0.123456789", "0.00,0000,0", "0.12,34568"),
        ("1e20", "#,##0", "100,000,000,000,000,000,000"),
        ("-1234567.5", "#,##0.0;(#,##0.0)", "(1,234,567.5)"),
        ("1234", "#,#,#,0", "1,2,3,4"),
        ("123456789", "#,##,###,0", "123,45,678,9"),
        ("5", "#,###,000,0", "0,0,0,5"),
    ] {
        let expr = format!("$formatNumber({value}, '{picture}')");
        assert_eq!(ev(&e, &expr, "{}"), format!("\"{want}\""), "{expr}");
    }
}
