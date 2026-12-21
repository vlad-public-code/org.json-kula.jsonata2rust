//! Unit tests: direct calls through `Ctx`, plus every single-call case of the official test suite
//! groups for these functions (`suite_cases.jsonl`, generated from `test/test-suite/groups`).

use crate::api::Engine;
use crate::runtime::builtins;
use crate::runtime::value::Value;
use crate::runtime::{Arena, Ctx};
use serde_json::Value as J;

const UNDEF: &str = "\u{0}undef";

fn json_eq(a: &J, b: &J) -> bool {
    match (a, b) {
        (J::Number(x), J::Number(y)) => x.as_f64() == y.as_f64(),
        (J::Array(x), J::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| json_eq(p, q)),
        (J::Object(x), J::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).map_or(false, |w| json_eq(v, w)))
        }
        _ => a == b,
    }
}

/// Calls builtin `name` with JSON arguments (`UNDEF` string = undefined). `Ok(None)` = undefined result.
fn call_with(name: &str, args: &[J], now_ms: i64) -> Result<Option<J>, String> {
    let engine = Engine::new();
    let docs: Vec<Option<crate::runtime::Document>> = args
        .iter()
        .map(|a| {
            if a.as_str() == Some(UNDEF) {
                None
            } else {
                Some(engine.parse_json(serde_json::to_vec(a).unwrap()).unwrap())
            }
        })
        .collect();
    let arena = Arena::new();
    let mut ctx = Ctx::new(&arena, engine.inner());
    ctx.now_ms.set(now_ms);
    let vals: Vec<Value> = docs.iter().map(|d| d.as_ref().map_or(Value::Undefined, |d| d.root())).collect();
    let f = builtins::all().into_iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no builtin {name}"));
    match (f.call)(&mut ctx, &vals) {
        Ok(v) if v.is_undefined() => Ok(None),
        Ok(v) => {
            let text = v.to_json_string().map_err(|e| e.code.clone())?;
            Ok(Some(serde_json::from_str(&text).unwrap()))
        }
        Err(e) => Err(e.code.clone()),
    }
}

fn call(name: &str, args: &[J]) -> Result<Option<J>, String> {
    call_with(name, args, 1_700_000_000_000)
}

fn u() -> J {
    J::String(UNDEF.into())
}

fn ok(name: &str, args: &[J], expected: J) {
    match call(name, args) {
        Ok(Some(v)) => assert!(json_eq(&v, &expected), "${name}({args:?}) = {v} expected {expected}"),
        other => panic!("${name}({args:?}) = {other:?} expected {expected}"),
    }
}

fn undef(name: &str, args: &[J]) {
    assert_eq!(call(name, args), Ok(None), "${name}({args:?})");
}

fn fails(name: &str, args: &[J], code: &str) {
    assert_eq!(call(name, args), Err(code.to_string()), "${name}({args:?})");
}

use serde_json::json;

#[test]
fn suite_cases() {
    let data = include_str!("suite_cases.jsonl");
    let (mut n, mut skipped, mut failed) = (0, 0, Vec::new());
    for line in data.lines().filter(|l| !l.is_empty()) {
        let row: Vec<J> = serde_json::from_str(line).unwrap();
        let name = row[0].as_str().unwrap();
        let args = row[1].as_array().unwrap();
        let kind = row[2].as_str().unwrap();
        let expr = row[4].as_str().unwrap();
        // signature validation (T04xx) is the compiler's job
        if kind == "err" && row[3].as_str().map_or(false, |c| c.starts_with("T04")) {
            skipped += 1;
            continue;
        }
        n += 1;
        let got = call(name, args);
        let good = match (kind, &got) {
            ("ok", Ok(Some(v))) => json_eq(v, &row[3]),
            ("undef", Ok(None)) => true,
            ("err", Err(c)) => Some(c.as_str()) == row[3].as_str(),
            _ => false,
        };
        if !good {
            failed.push(format!("{expr}\n   expected {kind} {}\n   got {got:?}", row[3]));
        }
    }
    println!("suite cases run: {n}, skipped (signature errors): {skipped}");
    assert!(failed.is_empty(), "{} of {n} failed:\n{}", failed.len(), failed.join("\n"));
    assert!(n > 300);
}

#[test]
fn number_function() {
    ok("number", &[json!(5)], json!(5));
    ok("number", &[json!("5")], json!(5));
    ok("number", &[json!("-1.5e2")], json!(-150));
    ok("number", &[json!("0x1F")], json!(31));
    ok("number", &[json!("0b101")], json!(5));
    ok("number", &[json!("0o17")], json!(15));
    ok("number", &[json!(true)], json!(1));
    ok("number", &[json!(false)], json!(0));
    undef("number", &[u()]);
    fails("number", &[json!("abc")], "D3030");
    fails("number", &[json!("1e999")], "D3030");
    fails("number", &[json!("")], "D3030");
    fails("number", &[json!(" 5")], "D3030");
    fails("number", &[J::Null], "D3030");
    fails("number", &[json!([1])], "D3030");
}

#[test]
fn math_docs_examples() {
    ok("abs", &[json!(-5)], json!(5));
    ok("abs", &[json!(5)], json!(5));
    ok("floor", &[json!(3.7)], json!(3));
    ok("floor", &[json!(-3.7)], json!(-4));
    ok("ceil", &[json!(3.2)], json!(4));
    ok("ceil", &[json!(-3.2)], json!(-3));
    ok("round", &[json!(123.456)], json!(123));
    ok("round", &[json!(123.456), json!(2)], json!(123.46));
    ok("round", &[json!(123.456), json!(-1)], json!(120));
    ok("round", &[json!(123.456), json!(-2)], json!(100));
    ok("round", &[json!(2.5)], json!(2));
    ok("round", &[json!(3.5)], json!(4));
    ok("round", &[json!(-0.5)], json!(0));
    ok("round", &[json!(-1.5)], json!(-2));
    ok("round", &[json!(1.125), json!(2)], json!(1.12));
    ok("round", &[json!(1.135), json!(2)], json!(1.14));
    ok("round", &[json!(11.5)], json!(12));
    ok("round", &[json!(1e21), json!(2)], json!(1e21));
    ok("power", &[json!(2), json!(8)], json!(256));
    ok("power", &[json!(2), json!(0.5)], json!(std::f64::consts::SQRT_2));
    ok("power", &[json!(2), json!(-2)], json!(0.25));
    fails("power", &[json!(-1), json!(0.5)], "D3061");
    fails("power", &[json!(10), json!(1000)], "D3061");
    ok("sqrt", &[json!(4)], json!(2));
    ok("sqrt", &[json!(2)], json!(std::f64::consts::SQRT_2));
    fails("sqrt", &[json!(-1)], "D3060");
    undef("sqrt", &[u()]);
    let r = call("random", &[]).unwrap().unwrap().as_f64().unwrap();
    assert!((0.0..1.0).contains(&r));
    let r2 = call("random", &[]).unwrap().unwrap().as_f64().unwrap();
    assert_ne!(r, r2);
}

#[test]
fn aggregates() {
    ok("sum", &[json!([1, 2, 3.5])], json!(6.5));
    ok("sum", &[json!([])], json!(0));
    ok("sum", &[json!(4)], json!(4));
    undef("sum", &[u()]);
    fails("sum", &[json!([1, "a"])], "T0412");
    ok("max", &[json!([1, 5, 3])], json!(5));
    ok("max", &[json!([-1, -5])], json!(-1));
    undef("max", &[json!([])]);
    undef("max", &[u()]);
    ok("min", &[json!([4, 2, 9])], json!(2));
    undef("min", &[json!([])]);
    ok("average", &[json!([1, 2, 3, 4])], json!(2.5));
    undef("average", &[json!([])]);
    undef("average", &[u()]);
    ok("average", &[json!(7)], json!(7));
}

#[test]
fn boolean_and_not() {
    for (v, b) in [
        (json!(true), true),
        (json!(false), false),
        (json!(0), false),
        (json!(1), true),
        (json!(""), false),
        (json!("a"), true),
        (J::Null, false),
        (json!([]), false),
        (json!([0, 0]), false),
        (json!([0, 1]), true),
        (json!({}), false),
        (json!({"a": 1}), true),
        (json!([[]]), false),
    ] {
        ok("boolean", &[v.clone()], json!(b));
        ok("not", &[v], json!(!b));
    }
    undef("boolean", &[u()]);
    undef("not", &[u()]);
}

#[test]
fn format_number_docs() {
    let f = |v: f64, p: &str| call("formatNumber", &[json!(v), json!(p)]).unwrap().unwrap();
    assert_eq!(f(12345.6, "#,###.00"), json!("12,345.60"));
    assert_eq!(f(12345678.9, "9,999.99"), json!("12,345,678.90"));
    assert_eq!(f(123412345678.9, "9,9,99.99"), json!("123412345,6,78.90"));
    assert_eq!(f(1234.5678, "00.000e0"), json!("12.346e2"));
    assert_eq!(f(34.555, "#0.00;(#0.00)"), json!("34.56"));
    assert_eq!(f(-34.555, "#0.00;(#0.00)"), json!("(34.56)"));
    assert_eq!(f(0.14, "01%"), json!("14%"));
    assert_eq!(f(0.0, "#"), json!("0"));
    assert_eq!(f(0.5, "#"), json!("0"));
    assert_eq!(f(1.5, "#"), json!("2"));
    assert_eq!(f(-0.5, "#"), json!("-0"));
    assert_eq!(f(1234567.891, "#,##0.00"), json!("1,234,567.89"));
    ok("formatNumber", &[json!(0.14), json!("###pm"), json!({"per-mille": "pm"})], json!("140pm"));
    ok(
        "formatNumber",
        &[json!(1234.5), json!("#.##0,00"), json!({"decimal-separator": ",", "grouping-separator": "."})],
        json!("1.234,50"),
    );
    undef("formatNumber", &[u(), json!("#")]);
}

#[test]
fn format_integer_docs() {
    let f = |v: f64, p: &str| call("formatInteger", &[json!(v), json!(p)]).unwrap().unwrap();
    assert_eq!(f(2012.0, "0001"), json!("2012"));
    assert_eq!(f(5.0, "0001"), json!("0005"));
    assert_eq!(f(1234567.0, "#,##0"), json!("1,234,567"));
    assert_eq!(f(21.0, "w"), json!("twenty-one"));
    assert_eq!(f(21.0, "Ww"), json!("Twenty-One"));
    assert_eq!(f(21.0, "W;o"), json!("TWENTY-FIRST"));
    assert_eq!(f(0.0, "w"), json!("zero"));
    assert_eq!(f(-5.0, "w"), json!("-five"));
    assert_eq!(f(4.0, "I"), json!("IV"));
    assert_eq!(f(2024.0, "i"), json!("mmxxiv"));
    assert_eq!(f(702.0, "A"), json!("ZZ"));
    assert_eq!(f(11.0, "0;o"), json!("11th"));
    assert_eq!(f(22.0, "0;o"), json!("22nd"));
    assert_eq!(f(13.0, "0;o"), json!("13th"));
    fails("formatInteger", &[json!(1), json!("x")], "D3130");
    undef("formatInteger", &[u(), json!("0")]);
}

#[test]
fn parse_integer_roundtrip() {
    for v in [1.0, 12.0, 99.0, 100.0, 101.0, 999.0, 1000.0, 1234.0, 12345.0, 1_000_001.0] {
        for pic in ["w", "W", "Ww", "w;o", "I", "i", "A", "a", "#,##0", "0000"] {
            if (pic == "I" || pic == "i") && v > 4000.0 {
                continue;
            }
            let s = call("formatInteger", &[json!(v), json!(pic)]).unwrap().unwrap();
            let back = call("parseInteger", &[s.clone(), json!(pic)]).unwrap().unwrap();
            assert_eq!(back.as_f64().unwrap(), v, "{v} {pic} -> {s}");
        }
    }
}

#[test]
fn date_time() {
    let from = |ms: i64, pic: &str| -> String {
        call("fromMillis", &[json!(ms), json!(pic)]).unwrap().unwrap().as_str().unwrap().to_string()
    };
    ok("fromMillis", &[json!(0)], json!("1970-01-01T00:00:00.000Z"));
    ok("fromMillis", &[json!(1521801216617i64)], json!("2018-03-23T10:33:36.617Z"));
    ok("fromMillis", &[json!(-1)], json!("1969-12-31T23:59:59.999Z"));
    ok("fromMillis", &[json!(253402300799999i64)], json!("9999-12-31T23:59:59.999Z"));
    ok("fromMillis", &[json!(951782400000i64)], json!("2000-02-29T00:00:00.000Z"));
    assert_eq!(from(1521801216617, "[Y0001]-[M01]-[D01]"), "2018-03-23");
    assert_eq!(from(1521801216617, "[H01]:[m01]:[s01]"), "10:33:36");
    assert_eq!(from(1521801216617, "[h]:[m] [PN]"), "10:33 AM");
    assert_eq!(from(1521801216617, "[FNn] [D1o] [MNn] [Y]"), "Friday 23rd March 2018");
    ok(
        "fromMillis",
        &[json!(1521801216617i64), json!("[Y]-[M01]-[D01] [H01]:[m01] [Z]"), json!("+0530")],
        json!("2018-03-23 16:03 +05:30"),
    );
    // toMillis
    ok("toMillis", &[json!("2018-03-23T10:33:36.617Z")], json!(1521801216617i64));
    ok("toMillis", &[json!("2018-03-23T10:33:36+0100")], json!(1521797616000i64));
    ok("toMillis", &[json!("2018-03-23T10:33:36.5-01:30")], json!(1521806616500i64));
    ok("toMillis", &[json!("2018-03")], json!(1519862400000i64));
    ok("toMillis", &[json!("1969-12-31T23:59:59.999Z")], json!(-1));
    fails("toMillis", &[json!("2018-03-23 10:33:00")], "D3110");
    undef("toMillis", &[u()]);
    ok("toMillis", &[json!("23/03/2018"), json!("[D01]/[M01]/[Y0001]")], json!(1521763200000i64));
    ok("toMillis", &[json!("2018-03-23 10:33:36"), json!("[Y]-[M]-[D] [H]:[m]:[s]")], json!(1521801216000i64));
    // round trip with a picture
    let pic = "[Y0001]-[M01]-[D01] [H01]:[m01]:[s01].[f001]";
    let s = from(1521801216617, pic);
    ok("toMillis", &[json!(s), json!(pic)], json!(1521801216617i64));
}

#[test]
fn now_and_millis() {
    let r = call_with("millis", &[], 1_521_801_216_617).unwrap().unwrap();
    assert_eq!(r.as_f64(), Some(1_521_801_216_617.0));
    let r = call_with("now", &[], 1_521_801_216_617).unwrap().unwrap();
    assert_eq!(r, json!("2018-03-23T10:33:36.617Z"));
    let r = call_with("now", &[json!("[Y]-[M01]-[D01]"), json!("-0500")], 1_521_801_216_617).unwrap().unwrap();
    assert_eq!(r, json!("2018-03-23"));
    let r = call_with("now", &[json!("[H01]:[m01]"), json!("+0100")], 1_521_801_216_617).unwrap().unwrap();
    assert_eq!(r, json!("11:33"));
    // time-only picture defaults the date from the captured clock
    let r = call_with("toMillis", &[json!("13:45"), json!("[H]:[m]")], 1_521_801_216_617).unwrap().unwrap();
    assert_eq!(r.as_f64(), Some(1_521_812_700_000.0));
}

#[test]
fn registered_names() {
    let names: Vec<&str> = builtins::all().iter().map(|f| f.name).collect();
    for n in [
        "number",
        "abs",
        "floor",
        "ceil",
        "round",
        "power",
        "sqrt",
        "random",
        "sum",
        "max",
        "min",
        "average",
        "boolean",
        "not",
        "formatNumber",
        "formatInteger",
        "parseInteger",
        "fromMillis",
        "toMillis",
        "now",
        "millis",
    ] {
        assert!(names.contains(&n), "{n} missing");
    }
}

#[test]
fn shift_decimal_matches_string_based_reference() {
    use super::{shift_decimal, shift_decimal_slow};
    let mut s = 0x2545_F491_4F6C_DD1Du64;
    let mut next = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    };
    for i in 0..300_000u64 {
        let r = next();
        let x = match i % 5 {
            0 => f64::from_bits(r),
            1 => (r % 100_000_000) as f64 / 100.0,
            2 => ((r % 2_000_000) as f64 - 1_000_000.0) / 1000.0,
            3 => (r >> 11) as f64 / (1u64 << 53) as f64 * 10f64.powi((r % 30) as i32 - 10),
            _ => 0.5 + (r % 1000) as f64,
        };
        let p = [0.0, 1.0, 2.0, 3.0, -1.0, -2.0, 6.0, -7.0, 15.0][(r % 9) as usize];
        let (a, b) = (shift_decimal(x, p), shift_decimal_slow(x, p));
        assert!(a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan()), "x={x:e} p={p}: {a:e} vs {b:e}");
    }
    for x in [0.0, -0.0, f64::INFINITY, f64::NEG_INFINITY, f64::NAN, 1e21, 1e-7, 123456789012345680000.0, 5e-324] {
        for p in [0.0, 2.0, -3.0, 1.5] {
            let (a, b) = (shift_decimal(x, p), shift_decimal_slow(x, p));
            assert!(a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan()), "x={x:e} p={p}: {a:e} vs {b:e}");
        }
    }
}
