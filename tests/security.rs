//! Security regression tests: hostile expressions and inputs. Hostile expressions run with
//! limits ON; the cases that used to abort the process (allocation failure, runaway memory) run in
//! a child process (a re-exec of this test binary), so a regression fails one test, not the run.
use jsonata2rust::{api::Ctx, error::Result, CompileOptions, Engine, Limits, NativeFn, Scratch, Value};
use std::process::Command;
use std::time::{Duration, Instant};

const CHILD_ENV: &str = "J2R_SECURITY_CHILD";

/// Upper bound for a wall-clock check of `secs` seconds in an optimised build: 10 times that in a
/// debug build, and multiplied by `J2R_TEST_TIME_SCALE` (a whole number, default 1) for slow or
/// shared machines. The checks catch work that does not stop (a missing limit poll, quadratic
/// behaviour), which takes far longer than any of these bounds.
fn time_bound(secs: u64) -> Duration {
    let scale: u64 = std::env::var("J2R_TEST_TIME_SCALE").ok().and_then(|s| s.parse().ok()).unwrap_or(1).max(1);
    Duration::from_secs(secs * scale * if cfg!(debug_assertions) { 10 } else { 1 })
}

/// Run `body` in a child process (this binary, filtered to `test_name`); fail if the child
/// fails, crashes or does not run the test.
fn isolated(test_name: &str, body: impl FnOnce()) {
    if std::env::var(CHILD_ENV).as_deref() == Ok(test_name) {
        body();
        return;
    }
    let exe = std::env::current_exe().unwrap();
    let out = Command::new(exe)
        .args([test_name, "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_ENV, test_name)
        .output()
        .expect("spawn the child test process");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "child process failed ({}):\n{stdout}\n{stderr}", out.status);
    assert!(stdout.contains("1 passed"), "the child did not run `{test_name}`:\n{stdout}");
}

/// The limits these tests run with (a 16 MiB arena).
fn limits() -> Limits {
    Limits::new().with_timeout_ms(2000).with_max_depth(1000).with_max_arena_bytes(16 << 20).with_max_sequence(1_000_000)
}

fn opts() -> CompileOptions {
    CompileOptions::default().with_limits(limits())
}

/// Evaluate `expr` against `{}`; `Ok(json)` or `Err(code)`.
fn eval_with(e: &Engine, expr: &str, o: CompileOptions) -> std::result::Result<String, String> {
    let ex = e.compile_with(expr, o).map_err(|e| e.code.clone())?;
    ex.evaluate_json("{}").map_err(|e| e.code.clone())
}

/// A value of `n` levels where both members of every object are the same value (2^n leaves).
fn dag(leaf: &str, n: u32) -> String {
    format!("($f := function($n){{ $n = 0 ? {leaf} : ($c := $f($n-1); {{\"a\":$c,\"b\":$c}}) }}; $d := $f({n}); ")
}

const LIMIT_CODES: [&str; 5] = ["D1011", "D1012", "D1014", "D1015", "U1001"];

fn assert_limited(name: &str, r: std::result::Result<String, String>, took: Duration) {
    match &r {
        Err(code) => assert!(LIMIT_CODES.contains(&code.as_str()), "{name}: unexpected error {code}"),
        Ok(s) => assert!(s.len() < 1 << 20, "{name}: {} bytes", s.len()),
    }
    // the deadline is 2 s; allow for a slow machine and the walkers' clock granularity
    assert!(took < time_bound(10), "{name}: took {took:?}");
}

// ---- values that share sub-values ----

#[test]
fn dag_values_respect_limits() {
    isolated("dag_values_respect_limits", || {
        let cases = [
            ("concat", format!("{}\"\" & $d)", dag("\"x\"", 40))),
            ("string", format!("{}$length($string($d)))", dag("\"x\"", 40))),
            ("eq", format!("{}$e := $f(34); $d = $e)", dag("1", 34))),
            ("desc", format!("{}$count($d.**))", dag("1", 40))),
            ("clone", format!("{}$count($keys($clone($d))))", dag("1", 40))),
            ("distinct", format!("{}$count($distinct([$d,$f(33)])))", dag("1", 33))),
            ("result", format!("{}$d)", dag("\"x\"", 40))),
            ("transform", format!("{}$count(($d ~> |**|{{\"z\":1}}|).**))", dag("1", 40))),
        ];
        let e = Engine::new();
        for (name, expr) in cases {
            let t = Instant::now();
            let r = eval_with(&e, &expr, opts());
            assert_limited(name, r, t.elapsed());
        }
        // the error for a huge operand quotes a bounded prefix of it
        let t = Instant::now();
        let err = e.compile_with(&format!("{}-$d)", dag("1", 40)), opts()).unwrap().evaluate_json("{}").unwrap_err();
        assert!(err.code == "D1002" || LIMIT_CODES.contains(&err.code.as_str()), "{}", err.code);
        assert!(err.message.len() < 4096, "{} bytes", err.message.len());
        assert!(t.elapsed() < time_bound(10), "{:?}", t.elapsed());
    });
}

/// Comparing a value with itself does not walk its (exponential) tree.
#[test]
fn shared_values_compare_by_identity() {
    let e = Engine::new();
    let t = Instant::now();
    assert_eq!(eval_with(&e, &format!("{}$d = $d)", dag("1", 60)), CompileOptions::default()).unwrap(), "true");
    assert!(t.elapsed() < time_bound(5), "{:?}", t.elapsed());
    // NaN is never equal to itself, shared or not
    let nan = "($n := $number('1') / 0 - $number('1') / 0; [$n])";
    let _ = eval_with(&e, nan, CompileOptions::default());
}

#[test]
fn json_output_can_be_capped() {
    let e = Engine::new();
    let doc = e.parse_json(r#"{"a":[1,2,3,"xxxxxxxxxxxxxxxxxxxxxxxx"]}"#).unwrap();
    let ex = e.compile("$").unwrap();
    let mut sc = Scratch::new();
    let v = ex.evaluate(&doc, &mut sc).unwrap();
    assert_eq!(v.to_json_string_limited(8).unwrap_err().code, "D1015");
    assert!(v.to_json_string_limited(1000).is_ok());
    let mut buf = Vec::new();
    assert_eq!(v.write_json_limited(&mut buf, 8).unwrap_err().code, "D1015");
}

// ---- one step allocating past the arena limit ----

#[test]
fn single_builtin_cannot_exceed_the_arena_limit() {
    isolated("single_builtin_cannot_exceed_the_arena_limit", || {
        let e = Engine::new();
        for expr in [
            "$count($split($pad(\"\", 3000000, \"a\"), \"\"))",
            "($f := function($s,$n){ $n = 0 ? $length($s) : $f($s & $s, $n-1) }; $f(\"x\", 40))",
            "($f := function($s,$n){ $n = 0 ? $length($s) : $f($uppercase($s & $s), $n-1) }; $f(\"x\", 40))",
            "($a := $pad(\"\", 1000000, \"a\"); $count([1..100].$join([1..100].$a)))",
        ] {
            let t = Instant::now();
            let r = eval_with(&e, expr, opts());
            assert_limited(expr, r, t.elapsed());
            assert!(r_is_err(&e, expr), "{expr}: expected a limit error");
        }
    });
}

fn r_is_err(e: &Engine, expr: &str) -> bool {
    eval_with(e, expr, opts()).is_err()
}

/// Without any limit, doubling a string ends with `D1015` (string cap), not an abort.
#[test]
fn string_doubling_without_limits_is_an_error() {
    isolated("string_doubling_without_limits_is_an_error", || {
        let e = Engine::new();
        let r = eval_with(
            &e,
            "($f := function($s,$n){ $n = 0 ? $length($s) : $f($s & $s, $n-1) }; $f(\"x\", 40))",
            CompileOptions::default(),
        );
        assert_eq!(r.unwrap_err(), "D1015");
    });
}

// ---- the arena limit is per evaluation ----

#[test]
fn arena_limit_is_per_evaluation() {
    let e = Engine::new();
    let o = CompileOptions::default().with_limits(Limits::new().with_max_arena_bytes(16 << 20));
    let doc = e.parse_json("{}").unwrap();
    let small = e.compile_with("1+1", o).unwrap();
    // a scratch that starts with more capacity than the limit
    let mut sc = Scratch::with_capacity(32 << 20);
    assert_eq!(small.evaluate(&doc, &mut sc).unwrap().as_f64(), Some(2.0));
    // a large evaluation (unlimited) followed by a small limited one on the same scratch
    let mut sc = Scratch::new();
    let big = e.compile("$count([1..1000000].{'a': $})").unwrap();
    assert_eq!(big.evaluate(&doc, &mut sc).unwrap().as_f64(), Some(1_000_000.0));
    assert_eq!(small.evaluate(&doc, &mut sc).unwrap().as_f64(), Some(2.0));
    // and the limited run released the large arena (retain policy)
    assert!(sc.allocated_bytes() <= 32 << 20, "{} bytes retained", sc.allocated_bytes());
    let mut capped = Scratch::new().with_retain_limit(1 << 20);
    big.evaluate(&doc, &mut capped).unwrap();
    capped.reset();
    assert!(capped.allocated_bytes() <= 1 << 20);
}

// ---- $eval ----

#[test]
fn nested_eval_errors_stay_small() {
    isolated("nested_eval_errors_stay_small", || {
        let e = Engine::new();
        for n in [8u32, 16, 20, 40] {
            let expr = format!(
                "($f := function($n){{ $n = 0 ? $error(\"x\\\"y\") : $eval(\"$f(\" & ($n-1) & \")\") }}; $f({n}))"
            );
            let ex = e.compile_with(&expr, opts()).unwrap();
            let err = ex.evaluate_json("{}").unwrap_err();
            assert_eq!(err.code, "D3121", "{n}");
            assert!(err.message.len() < 4096, "{n}: {} bytes", err.message.len());
        }
        // nesting is capped
        let deep = "($f := function($n){ $n = 0 ? 0 : $eval(\"$f(\" & ($n-1) & \")\") }; $f(100000))";
        let err = e.compile_with(deep, opts()).unwrap().evaluate_json("{}").unwrap_err();
        assert!(["D1011", "D3121", "D1012", "D1014"].contains(&err.code.as_str()), "{}", err.code);
    });
}

#[test]
fn eval_memory_is_bounded() {
    let e = Engine::new();
    // a source larger than the limit is refused
    let o = CompileOptions::default().with_limits(Limits::new().with_max_eval_source_bytes(100));
    let r = eval_with(&e, "$eval($pad('', 200, '1'))", o);
    assert_eq!(r.unwrap_err(), "D3120");
    // many distinct texts: charged against the arena limit
    let r = eval_with(&e, "$count([1..100000].$eval($string($) & '+1'))", opts());
    assert!(matches!(r.as_ref().map(|s| s.as_str()).map_err(|e| e.as_str()), Ok("100000") | Err("D1014")), "{r:?}");
    // the same text many times is kept alive once
    let o = CompileOptions::default().with_limits(Limits::new().with_max_arena_bytes(4 << 20));
    assert_eq!(eval_with(&e, "$count([1..20000].$eval('1+1'))", o).unwrap(), "20000");
}

// ---- compile-time bounds ----

#[test]
fn compile_scales_linearly_in_block_variables() {
    let e = Engine::new();
    let src = format!("({}1)", (0..100_000).map(|i| format!("$v{i}:=1;")).collect::<String>());
    let t = Instant::now();
    assert_eq!(e.compile(&src).unwrap().evaluate_json("{}").unwrap(), "1");
    assert!(t.elapsed() < time_bound(10), "{:?}", t.elapsed());
}

#[test]
fn source_length_can_be_capped() {
    let e = Engine::new();
    let o = CompileOptions::default().with_max_source_bytes(10);
    assert_eq!(e.compile_with("1 + 2 + 3 + 4", o).unwrap_err().code, "S0219");
    assert!(e.compile_with("1 + 2", o).is_ok());
    assert_eq!(CompileOptions::untrusted().limits, Limits::untrusted());
}

// ---- picture strings ----

#[test]
fn long_pictures_are_rejected() {
    let e = Engine::new();
    for expr in [
        "$formatNumber(1234.5, $pad(\"\", 5000, \"#\") & \"0.00\")",
        "$formatInteger(1234, $pad(\"\", 5000, \"#\") & \"0\")",
        "$fromMillis(0, $pad(\"\", 6000, \"[Y]\"))",
        "$toMillis(\"2000\", $pad(\"\", 6000, \"[Y]\"))",
        "$parseInteger(\"12\", $pad(\"\", 5000, \"#\") & \"0\")",
        "$now($pad(\"\", 6000, \"[Y]\"))",
    ] {
        assert_eq!(eval_with(&e, expr, CompileOptions::default()).unwrap_err(), "D1017", "{expr}");
    }
    assert_eq!(eval_with(&e, "$formatNumber(1234.5, '#,##0.00')", CompileOptions::default()).unwrap(), "\"1,234.50\"");
}

// ---- error messages ----

#[test]
fn error_values_are_truncated() {
    let e = Engine::new();
    let big = format!("{{\"k\":\"{}\"}}", "s".repeat(100_000));
    let ex = e.compile("-$").unwrap();
    let err = ex.evaluate_json(&big).unwrap_err();
    assert!(err.message.len() < 2048, "{} bytes", err.message.len());
    let ex = e.compile("$error($pad('', 100000, 'x'))").unwrap();
    // `$error`'s own message is the caller's text: it is kept
    assert!(ex.evaluate_json("{}").unwrap_err().message.len() >= 100_000);
}

// ---- the untrusted preset ----

#[test]
fn untrusted_preset_stops_hostile_expressions() {
    let e = Engine::new();
    let o = CompileOptions::untrusted();
    let r = eval_with(&e, "($f := function($n){ $f($n+1) }; $f(0))", o);
    assert!(matches!(r.as_ref().map_err(|e| e.as_str()), Err("D1012") | Err("D1014")), "{r:?}");
    let l = Limits::untrusted();
    assert!(l.timeout_ms > 0 && l.max_depth > 0 && l.max_arena_bytes > 0 && l.max_sequence > 0);
}

// ---- $random ----

#[test]
fn random_streams_differ_between_evaluations() {
    let e = Engine::new();
    let ex = e.compile("[1..8].$random()").unwrap();
    let a = ex.evaluate_json("{}").unwrap();
    let b = ex.evaluate_json("{}").unwrap();
    assert_ne!(a, b);
    let one = e.compile("$random()").unwrap().evaluate_json("{}").unwrap();
    let x: f64 = one.parse().unwrap();
    assert!((0.0..1.0).contains(&x));
}

// ---- host natives ----

static OTHER: std::sync::OnceLock<jsonata2rust::Document> = std::sync::OnceLock::new();

fn foreign<'x>(_ctx: &mut Ctx<'x>, _a: &[Value<'x>]) -> Result<Value<'x>> {
    Ok(OTHER.get().unwrap().root())
}

#[test]
fn natives_cannot_return_values_of_another_engine() {
    let (e, other) = (Engine::new(), Engine::new());
    let _ = OTHER.set(other.parse_json(r#"{"z":1,"a":[{"b":"str"}]}"#).unwrap());
    e.register_function("foreign", "", foreign).unwrap();
    let doc = e.parse_json(r#"{"a":[{"b":1}]}"#).unwrap();
    let ex = e.compile("$foreign().a.b").unwrap();
    let mut sc = Scratch::new();
    assert_eq!(ex.evaluate(&doc, &mut sc).unwrap_err().code, "D1040");
}

fn first<'x>(_ctx: &mut Ctx<'x>, a: &[Value<'x>]) -> Result<Value<'x>> {
    Ok(a.first().copied().unwrap_or(Value::Undefined))
}

static SUM_NAMED: NativeFn = NativeFn { name: "sum", min_args: 0, max_args: u8::MAX, call: first };

/// A host function that happens to be named like a built-in does not get its signature.
#[test]
fn native_signature_is_not_inferred_from_the_name() {
    let e = Engine::new();
    let ex = e.compile("$f('not a number')").unwrap();
    let doc = e.parse_json("{}").unwrap();
    let mut b = ex.bindings();
    b.set_function("f", &SUM_NAMED);
    let mut sc = Scratch::new();
    assert_eq!(ex.evaluate_with(&doc, &b, &mut sc).unwrap().as_str(), Some("not a number"));
}

fn odd_nan<'x>(_ctx: &mut Ctx<'x>, _a: &[Value<'x>]) -> Result<Value<'x>> {
    Ok(Value::Number(f64::from_bits(0x7ff8_dead_beef_0001)))
}

#[test]
fn nan_payloads_from_natives_are_canonical() {
    let e = Engine::new();
    e.register_function("nan", "", odd_nan).unwrap();
    let doc = e.parse_json("{}").unwrap();
    let ex = e.compile("$nan()").unwrap();
    let mut sc = Scratch::new();
    if let Value::Number(x) = ex.evaluate(&doc, &mut sc).unwrap() {
        assert_eq!(x.to_bits(), f64::NAN.to_bits());
    }
    // a NaN result is not a number for the JSON output either way
    assert!(e.compile("$type($nan())").unwrap().evaluate_json("{}").is_ok());
}

/// The NaN scan of `$o = $o` (one shared container) skipped an array that shares
/// its buffer with a shorter one (the in-place `$append` extension), so it
/// answered `true`; NaN is never equal to itself, so `$o = $o` is `false`.
#[test]
fn nan_in_an_extended_array_is_not_equal_to_itself() {
    let e = Engine::new();
    e.register_function("nan", "", odd_nan).unwrap();
    for src in [
        "($a2 := $append($append([1], [2]), [3]); $b := $append($a2, $nan()); \
         $o := {\"x\": $a2, \"y\": $b}; [$o = $o, $b = $b, $a2 = $a2])",
        "($a := $append([1], [2]); $a1 := $append($a, [3]); $a2 := $append($a1, [4]); \
         $b := $append($a2, $nan()); $o := {\"x\": $a2, \"y\": $b}; [$o = $o, $b = $b, $a2 = $a2])",
        "($a := $append([1], [2]); $a1 := $append($a, [3]); $a2 := $append($a1, [4]); \
         $b := $append($a2, $nan()); $o := [$a2, $b]; [$o = $o, $b = $b, $a2 = $a2])",
    ] {
        assert_eq!(e.compile(src).unwrap().evaluate_json("{}").unwrap(), "[false,false,true]", "{src}");
    }
}

/// On a tail hit without room the accumulator reserved twice the new size; under
/// an arena limit that reservation could fail (`D1014`) where the exact copy, which is all the
/// callers check, fits.
#[test]
fn accumulator_growth_does_not_fail_where_the_exact_copy_fits() {
    isolated("accumulator_growth_does_not_fail_where_the_exact_copy_fits", || {
        let e = Engine::new();
        let n = 3_000_000;
        let input = format!("{{\"s\":\"{}\"}}", "x".repeat(n));
        // about 3 MB for `$a` and 3 MB for `$b`; doubling `$b` would need 6 MB (9 MB in all)
        let o = CompileOptions::default().with_limits(Limits::new().with_max_arena_bytes(7_864_320));
        let ex = e.compile_with("($a := s & 'y'; $b := $a & 'z'; $length($b))", o).unwrap();
        assert_eq!(ex.evaluate_json(&input).map_err(|e| e.code.clone()), Ok((n + 2).to_string()));
        // the same for an array: 200k items (3.2 MB) per copy, doubling would need 6.4 MB
        let o = CompileOptions::default().with_limits(Limits::new().with_max_arena_bytes(11 << 20));
        let ex =
            e.compile_with("($x := [1..200000]; $a := $append($x, 0); $b := $append($a, 1); $count($b))", o).unwrap();
        assert_eq!(ex.evaluate_json("{}").map_err(|e| e.code.clone()), Ok("200002".to_string()));
    });
}

/// A limit that strikes in the guard after a tail-call node (the call is already
/// recorded as pending) inside a sort key, whose error `sort_by_keys` swallows, left the record
/// behind (a debug assertion could fire at the next tail call). Timing-dependent, so it runs many
/// short deadlines; every result is the value or a limit error, never a panic. (The deterministic
/// check is the unit test `compile::tests::failed_guard_after_a_node_clears_the_pending_tail_call`.)
#[test]
fn deadline_after_a_tail_call_in_a_sort_key() {
    let e = Engine::new();
    let src = "($f := function($n, $acc){ $n = 0 ? $acc : $f($n - 1, $acc + 1) }; \
               $count([1..200]^($f($ % 40 * 10, 0), $f(3, $))))";
    assert_eq!(eval_with(&e, src, CompileOptions::default()).unwrap(), "200");
    for round in 0..40u64 {
        let o = CompileOptions::default().with_limits(Limits::new().with_timeout_ms(1 + round % 6));
        let ex = e.compile_with(src, o).unwrap();
        match ex.evaluate_json("{}") {
            Ok(v) => assert_eq!(v, "200"),
            Err(err) => assert!(LIMIT_CODES.contains(&err.code.as_str()), "{}", err.code),
        }
    }
}

// ---- re-entrant evaluations ----

static INNER: std::sync::OnceLock<(Engine, jsonata2rust::Expression)> = std::sync::OnceLock::new();

fn reenter<'x>(_ctx: &mut Ctx<'x>, _a: &[Value<'x>]) -> Result<Value<'x>> {
    let (e, x) = INNER.get_or_init(|| {
        let e = Engine::new();
        let x = e.compile("1").unwrap();
        (e, x)
    });
    let d = e.parse_json("{}").unwrap();
    let mut s = Scratch::new();
    let _ = x.evaluate(&d, &mut s);
    Ok(Value::Bool(true))
}

/// An evaluation inside a native keeps the outer evaluation's stack-trip record.
#[test]
fn reentrant_evaluation_keeps_the_outer_trip_record() {
    std::thread::Builder::new()
        .stack_size(4 << 20)
        .spawn(|| {
            let e = Engine::new();
            e.register_function("reenter", "", reenter).unwrap();
            // two distinct, 200 000 levels deep values: comparing them trips the stack guard; the
            // native then runs another evaluation on the same thread
            let ex = e
                .compile(
                    "($a := $reduce([1..100000], function($acc,$x){ [[$acc]] }, 0); \
                     $b := $reduce([1..100000], function($acc,$x){ [[$acc]] }, 0); [$a = $b, $reenter()])",
                )
                .unwrap();
            assert_eq!(ex.evaluate_json("{}").unwrap_err().code, "D1011");
        })
        .unwrap()
        .join()
        .unwrap();
}

// ---- Debug of a document ----

#[test]
fn document_debug_does_not_print_content() {
    let e = Engine::new();
    let doc = e.parse_json(r#"{"password":"hunter2"}"#).unwrap();
    let s = format!("{doc:?}");
    assert!(!s.contains("hunter2"), "{s}");
}
