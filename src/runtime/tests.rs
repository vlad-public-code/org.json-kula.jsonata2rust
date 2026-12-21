//! Cross-module tests for the value layer: round trips against serde_json (both input kinds),
//! thread safety, arena reuse, parser edge cases and the ingest benchmark (`--ignored`).

use std::sync::Arc;

use crate::api::{Engine, Scratch};
use crate::runtime::json::JsonOptions;
use crate::runtime::value::{FuncData, NativeFn, Value};
use crate::runtime::{Arena, Ctx};
use serde_json::Value as J;

// ---- tiny deterministic generator ------------------------------------------------------------

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const KEYS: &[&str] =
    &["id", "name", "price", "qty", "tags", "a", "b", "c", "x\"y", "é", "k\\", "", "long key with spaces"];
const STRS: &[&str] = &[
    "",
    "hello",
    "héllo wörld",
    "tab\there",
    "nl\nline",
    "quote\"q",
    "back\\slash",
    "ctl\u{1}\u{1f}",
    "emoji \u{1F600} ok",
    "\u{2028}\u{2029}",
    "del\u{7f}",
    "日本語",
];

fn gen_scalar(r: &mut Rng) -> J {
    match r.below(7) {
        0 => J::Null,
        1 => J::Bool(r.below(2) == 0),
        2 => J::from((r.next() as i64) >> 11), // within +-2^52
        3 => J::from(r.below(1000) as i64 - 500),
        4 => {
            let f = (r.next() >> 11) as f64 / 1000.0 * if r.below(2) == 0 { 1.0 } else { -1.0 };
            if f.fract() == 0.0 {
                J::from(f + 0.5)
            } else {
                J::from(f)
            }
        }
        5 => {
            let f = (r.below(9000) as f64 + 1.1) * 10f64.powi(r.below(40) as i32 - 20);
            J::from(f)
        }
        _ => J::String(STRS[r.below(STRS.len() as u64) as usize].to_string()),
    }
}

fn gen_value(r: &mut Rng, depth: u32) -> J {
    let k = if depth >= 5 { r.below(3) } else { r.below(6) };
    match k {
        0..=2 => gen_scalar(r),
        3 | 4 => {
            let n = r.below(6);
            J::Array((0..n).map(|_| gen_value(r, depth + 1)).collect())
        }
        _ => {
            let n = r.below(8);
            let mut m = serde_json::Map::new();
            for _ in 0..n {
                let key = if r.below(20) == 0 {
                    format!("rare{}", r.below(100000))
                } else {
                    KEYS[r.below(KEYS.len() as u64) as usize].to_string()
                };
                m.insert(key, gen_value(r, depth + 1));
            }
            J::Object(m)
        }
    }
}

/// Equality that treats numbers as f64 (so `1` == `1.0`) and objects as unordered maps.
fn eq_norm(a: &J, b: &J) -> bool {
    match (a, b) {
        (J::Number(x), J::Number(y)) => x.as_f64() == y.as_f64(),
        (J::Array(x), J::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| eq_norm(p, q)),
        (J::Object(x), J::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, p)| y.get(k).map_or(false, |q| eq_norm(p, q)))
        }
        _ => a == b,
    }
}

#[test]
fn roundtrip_vs_serde_both_input_kinds() {
    let engine = Engine::new();
    let arena = Arena::new();
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    for i in 0..(if cfg!(miri) { 25 } else { 1500 }) {
        let v = gen_value(&mut r, 0);
        let text = serde_json::to_string(&v).unwrap();

        // Document path
        let doc = engine.parse_json(&text).unwrap();
        let out = doc.root().to_json_string().unwrap();
        // (serde_json's default float parser is not correctly rounded, so re-parse with ours.)
        let fv = Value::from_serde(&arena, &v);
        let again = engine.parse_json(&out).unwrap();
        assert!(again.root().deep_equal(fv), "doc roundtrip #{i}\n in: {text}\nout: {out}");
        // the owned conversion agrees too
        assert!(eq_norm(&v, &doc.root().to_serde().unwrap()), "to_serde #{i}");

        // Foreign path (serde tree evaluated in place)
        let fout = fv.to_json_string().unwrap();
        assert!(engine.parse_json(&fout).unwrap().root().deep_equal(fv), "foreign roundtrip #{i}");
        // serde_json::to_string emits sorted keys, same as the foreign map; the Document keeps
        // text order, which is the same here.
        assert_eq!(out, fout, "document vs foreign output #{i}");

        // Serialize impl
        let via_serde = serde_json::to_string(&doc.root()).unwrap();
        assert!(engine.parse_json(&via_serde).unwrap().root().deep_equal(fv));

        // equality across kinds, and inequality after mutation
        assert!(doc.root().deep_equal(fv), "deep_equal #{i}");
        assert!(fv.deep_equal(doc.root()));
        if let J::Array(a) = &v {
            let mut w = a.clone();
            w.push(J::Null);
            let wv = J::Array(w);
            assert!(!doc.root().deep_equal(Value::from_serde(&arena, &wv)));
        }
    }
}

#[test]
fn shapes_shared_across_documents() {
    let engine = Engine::new();
    let d1 = engine.parse_json(r#"{"a":1,"b":[{"x":1,"y":2},{"x":3,"y":4}]}"#).unwrap();
    let d2 = engine.parse_json(r#"{"a":9,"b":[{"x":5,"y":6}]}"#).unwrap();
    let before = engine.inner().shape_count();
    let shape_of = |v: Value<'_>| match v {
        Value::Object(o) => o.shape.id(),
        _ => panic!(),
    };
    let a = Arena::new();
    assert_eq!(shape_of(d1.root()), shape_of(d2.root()));
    let e1 = d1.root().object_get("b", &a).array_get(0, &a);
    let e2 = d2.root().object_get("b", &a).array_get(0, &a);
    assert_eq!(shape_of(e1), shape_of(e2));
    let _ = engine.parse_json(r#"{"a":9,"b":[{"x":5,"y":6}]}"#).unwrap();
    assert_eq!(engine.inner().shape_count(), before);
}

#[test]
fn parser_semantics() {
    let engine = Engine::new();
    let p = |s: &str| engine.parse_json(s).map(|d| d.root().to_json_string().unwrap());
    // duplicate keys: first position, last value
    assert_eq!(p(r#"{"a":1,"b":2,"a":3}"#).unwrap(), r#"{"a":3,"b":2}"#);
    // escapes and surrogates
    assert_eq!(p(r#""\u00e9\ud83d\ude00\n\/""#).unwrap(), "\"é\u{1F600}\\n/\"");
    assert_eq!(p(r#""\ud800x""#).unwrap(), "\"\u{FFFD}x\"");
    assert_eq!(p(r#""\ude00""#).unwrap(), "\"\u{FFFD}\"");
    assert_eq!(p(r#""\ud83d\u0041""#).unwrap(), "\"\u{FFFD}A\"");
    // numbers
    assert_eq!(
        p("[0,-0,1.5,-2e3,1E+2,123456789012345678901234567890]").unwrap(),
        "[0,0,1.5,-2000,100,1.2345678901234568e+29]"
    );
    assert_eq!(p("  [ ]  ").unwrap(), "[]");
    assert_eq!(p(r#"{"":{}}"#).unwrap(), r#"{"":{}}"#);
    // invalid
    for bad in [
        "",
        " ",
        "{",
        "[1,]",
        "{\"a\":}",
        "{'a':1}",
        "[1 2]",
        "01",
        "1.",
        ".5",
        "-",
        "1e",
        "+1",
        "tru",
        "nul",
        "\"abc",
        "\"a\nb\"",
        "\"\\x\"",
        "\"\\u12\"",
        "[1]x",
        "{\"a\" 1}",
        "{\"a\":1,}",
        "[",
        "\u{feff}1",
        "NaN",
        "Infinity",
    ] {
        let e = p(bad).unwrap_err();
        assert_eq!(e.code, "J0001", "{bad:?}");
    }
    assert!(engine.parse_json([0xffu8, 0xfe]).is_err());
    // depth guard
    let deep_ok = format!("{}{}", "[".repeat(250), "]".repeat(250));
    assert!(engine.parse_json(&deep_ok).is_ok());
    let deep_bad = format!("{}{}", "[".repeat(300), "]".repeat(300));
    assert!(engine.parse_json(&deep_bad).unwrap_err().message.contains("nesting"));
    let deep_obj = format!("{}1{}", "{\"a\":".repeat(300), "}".repeat(300));
    assert!(engine.parse_json(&deep_obj).is_err());
    // error position info
    let e = engine.parse_json("{\n  \"a\": ?}").unwrap_err();
    assert!(e.message.contains("line 2"), "{}", e.message);
}

#[test]
fn big_numbers_and_non_finite() {
    let engine = Engine::new();
    let d = engine.parse_json("[1e400, 1]").unwrap();
    assert_eq!(d.root().array_get(0, &Arena::new()).as_f64(), Some(f64::INFINITY));
    let e = d.root().to_json_string().unwrap_err();
    assert_eq!(e.code, "D1001");
    let top = engine.parse_json("1e999").unwrap().root().to_json_string().unwrap_err();
    assert_eq!(top.code, "D3001");
    assert!(d.root().to_serde().is_err());
}

#[test]
fn serialisation_semantics() {
    let engine = Engine::new();
    let a = Arena::new();
    let e = engine.inner();
    // undefined: omitted in objects, filtered from arrays, nothing at top level
    let o = a.object_from_pairs(e, &[("a", Value::Undefined), ("b", Value::Number(-0.0)), ("c", Value::Null)]);
    assert_eq!(o.to_json_string().unwrap(), r#"{"b":0,"c":null}"#);
    let arr = a.array(&[Value::Undefined, Value::Number(0.1 + 0.2), Value::Bool(true)], 0);
    assert_eq!(arr.to_json_string().unwrap(), "[0.30000000000000004,true]");
    assert_eq!(arr.to_json_string_opts(JsonOptions::for_string(false)).unwrap(), "[0.3,true]");
    assert_eq!(Value::Undefined.to_json_string().unwrap(), "");
    // functions and regexes
    static F: NativeFn = NativeFn { name: "f", min_args: 0, max_args: 0, call: |_, _| Ok(Value::Null) };
    let fd = FuncData::Native(&F);
    let fv = Value::Function(&fd);
    assert_eq!(a.array(&[fv, Value::Number(1.0)], 0).to_json_string().unwrap(), r#"["",1]"#);
    // control characters
    assert_eq!(
        a.str("a\u{1}\u{8}\u{c}\"\\\u{7f}\u{2028}").to_json_string().unwrap(),
        "\"a\\u0001\\b\\f\\\"\\\\\u{7f}\u{2028}\""
    );
    // pretty
    let doc = engine.parse_json(r#"{"a":[1,{"b":[]},{}],"c":"x"}"#).unwrap();
    let pretty = doc.root().to_json_string_opts(JsonOptions::default().with_indent(2)).unwrap();
    let expect = "{\n  \"a\": [\n    1,\n    {\n      \"b\": []\n    },\n    {}\n  ],\n  \"c\": \"x\"\n}";
    assert_eq!(pretty, expect);
    // write_json into an io::Write
    let mut buf = Vec::new();
    doc.root().write_json(&mut buf).unwrap();
    assert_eq!(String::from_utf8(buf).unwrap(), r#"{"a":[1,{"b":[]},{}],"c":"x"}"#);
}

#[test]
fn truthiness_and_equality() {
    let engine = Engine::new();
    let a = Arena::new();
    let t = |s: &str| engine.parse_json(s).unwrap().root().boolean_cast();
    assert_eq!(t("[]"), Some(false));
    assert_eq!(t("[0]"), Some(false));
    assert_eq!(t("[0,1]"), Some(true));
    assert_eq!(t("[[0],[[]]]"), Some(false));
    assert_eq!(t("{}"), Some(false));
    assert_eq!(t(r#"{"a":0}"#), Some(true));
    assert_eq!(t(r#""""#), Some(false));
    assert_eq!(t(r#""0""#), Some(true));
    assert_eq!(t("0"), Some(false));
    assert_eq!(t("null"), Some(false));
    assert_eq!(Value::Undefined.boolean_cast(), None);
    let d1 = engine.parse_json(r#"{"a":[1,2,{"z":null}],"b":"s"}"#).unwrap();
    let d2 = engine.parse_json(r#"{"b":"s","a":[1,2,{"z":null}]}"#).unwrap();
    let d3 = engine.parse_json(r#"{"b":"s","a":[1,2,{"z":0}]}"#).unwrap();
    assert!(d1.root().deep_equal(d2.root()));
    assert!(!d1.root().deep_equal(d3.root()));
    assert!(Value::Number(f64::NAN).deep_equal(Value::Number(f64::NAN)) == false);
    assert!(Value::Number(0.0).deep_equal(Value::Number(-0.0)));
    assert!(!Value::Undefined.jsonata_eq(Value::Undefined));
    assert!(Value::Undefined.deep_equal(Value::Undefined));
    assert!(!a.str("1").deep_equal(Value::Number(1.0)));
}

#[test]
fn foreign_accessors() {
    let a = Arena::new();
    let j: J = serde_json::json!({"s": "héllo", "n": 3, "arr": [1, "two", null, {"k": true}]});
    let v = Value::from_serde(&a, &j);
    assert!(v.is_object());
    assert_eq!(v.object_len(), 3);
    let s = v.object_get("s", &a);
    assert_eq!(s.as_str(), Some("héllo"));
    assert_eq!(s.str_char_len(), Some(5));
    assert_eq!(v.object_get("n", &a).as_f64(), Some(3.0));
    let arr = v.object_get("arr", &a);
    assert!(arr.is_array() && !arr.is_sequence());
    assert_eq!(arr.array_len(), 4);
    let kinds: Vec<&str> = arr.array_iter(&a).map(|x| x.type_name()).collect();
    assert_eq!(kinds, ["number", "string", "null", "object"]);
    assert_eq!(arr.array_get(3, &a).object_get("k", &a).as_bool(), Some(true));
    assert!(arr.array_get(9, &a).is_undefined());
    let keys: Vec<&str> = v.object_iter(&a).map(|(k, _)| k).collect();
    let want: Vec<&str> = j.as_object().unwrap().keys().map(|k| k.as_str()).collect();
    assert_eq!(keys, want); // whatever order the caller's map yields
}

#[test]
fn concurrency() {
    let engine = Engine::new();
    let mut r = Rng(42);
    let texts: Vec<String> =
        (0..(if cfg!(miri) { 8 } else { 64 })).map(|_| serde_json::to_string(&gen_value(&mut r, 0)).unwrap()).collect();
    let expected: Vec<String> =
        texts.iter().map(|t| engine.parse_json(t).unwrap().root().to_json_string().unwrap()).collect();

    // Engine shared by many threads parsing concurrently (shape table + interner contention).
    let engine = Arc::new(engine);
    let texts = Arc::new(texts);
    let expected = Arc::new(expected);
    let handles: Vec<_> = (0..8)
        .map(|t| {
            let (engine, texts, expected) = (engine.clone(), texts.clone(), expected.clone());
            std::thread::spawn(move || {
                for round in 0..(if cfg!(miri) { 1 } else { 20 }) {
                    for i in 0..texts.len() {
                        let i = (i + t * 7 + round) % texts.len();
                        let d = engine.parse_json(&texts[i]).unwrap();
                        assert_eq!(d.root().to_json_string().unwrap(), expected[i]);
                    }
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }

    // One Document shared by reference across threads.
    let doc = Arc::new(engine.parse_json(&texts[3]).unwrap());
    let want = expected[3].clone();
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let (doc, want) = (doc.clone(), want.clone());
            std::thread::spawn(move || {
                let arena = Arena::new();
                for _ in 0..(if cfg!(miri) { 3 } else { 200 }) {
                    assert_eq!(doc.root().to_json_string().unwrap(), want);
                    for (_, v) in doc.root().object_iter(&arena) {
                        let _ = v.boolean_cast();
                    }
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    // Scoped threads borrowing one Document.
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| assert_eq!(doc.root().to_json_string().unwrap(), want));
        }
    });
}

#[test]
fn dictionary_documents() {
    let engine = Engine::new();
    // 200 distinct keys in one object -> dictionary mode, still correct.
    let mut text = String::from("{");
    for i in 0..200 {
        if i > 0 {
            text.push(',');
        }
        text.push_str(&format!("\"k{i}\":{i}"));
    }
    text.push('}');
    let d = engine.parse_json(&text).unwrap();
    match d.root() {
        Value::Object(o) => assert!(o.dict.is_some()),
        _ => panic!(),
    }
    let a = Arena::new();
    assert_eq!(d.root().object_get("k150", &a).as_f64(), Some(150.0));
    assert_eq!(d.root().to_json_string().unwrap(), text);
    // duplicates inside a dictionary object
    let text2 = format!("{},\"k3\":99}}", &text[..text.len() - 1]);
    let d2 = engine.parse_json(&text2).unwrap();
    assert_eq!(d2.root().object_get("k3", &a).as_f64(), Some(99.0));
    assert_eq!(d2.root().object_len(), 200);
}

#[test]
fn scratch_reuse_does_not_allocate() {
    let engine = Engine::new();
    let doc = engine.parse_json(r#"{"items":[{"n":"a","v":1},{"n":"b","v":2},{"n":"cc","v":3}]}"#).unwrap();
    let mut scratch = Scratch::new();
    let mut sizes = Vec::new();
    for _ in 0..6 {
        {
            let arena = scratch.arena();
            let mut out = arena.vec();
            for _ in 0..(if cfg!(miri) { 20 } else { 2000 }) {
                for it in doc.root().object_get("items", arena).array_iter(arena) {
                    let n = it.object_get("n", arena);
                    let v = it.object_get("v", arena).as_f64().unwrap();
                    let o = arena.object_from_pairs(engine.inner(), &[("n", n), ("v2", Value::Number(v * 2.0))]);
                    out.push(o);
                }
            }
            let seq = arena.array_from_vec(out, crate::runtime::flags::SEQUENCE);
            assert!(seq.array_len() >= 60);
            let _ = arena.str_concat(&["x", "y"]);
        }
        sizes.push(scratch.allocated_bytes());
        scratch.reset();
        sizes.push(scratch.allocated_bytes());
    }
    // After the first warm-up round the arena capacity never changes again.
    let steady = &sizes[4..];
    assert!(steady.windows(2).all(|w| w[0] == w[1]), "arena capacity not stable: {sizes:?}");
}

#[test]
fn native_builtin_via_ctx() {
    // A $map-like builtin written against Ctx only, calling a native function value back.
    fn map_fn<'a>(ctx: &mut Ctx<'a>, args: &[Value<'a>]) -> crate::error::Result<Value<'a>> {
        let (arr, f) = (args[0], args[1]);
        let mut out = ctx.arena.vec();
        let items: Vec<Value<'a>> = arr.array_iter(ctx.arena).collect();
        for it in items {
            let r = ctx.call(f, &[it])?;
            if !r.is_undefined() {
                out.push(r);
            }
        }
        Ok(ctx.arena.array_from_vec(out, crate::runtime::flags::SEQUENCE))
    }
    fn double<'a>(_: &mut Ctx<'a>, args: &[Value<'a>]) -> crate::error::Result<Value<'a>> {
        Ok(Value::Number(args[0].as_f64().unwrap_or(0.0) * 2.0))
    }
    fn add<'a>(_: &mut Ctx<'a>, args: &[Value<'a>]) -> crate::error::Result<Value<'a>> {
        Ok(Value::Number(args[0].as_f64().unwrap() + args[1].as_f64().unwrap()))
    }
    static DOUBLE: NativeFn = NativeFn { name: "double", min_args: 1, max_args: 1, call: double };
    static ADD: NativeFn = NativeFn { name: "add", min_args: 2, max_args: 2, call: add };

    let engine = Engine::new();
    let arena = Arena::new();
    let mut ctx = Ctx::new(&arena, engine.inner());
    assert!(ctx.now() > 1_600_000_000_000);
    let input = serde_json::json!([1, 2, 3]);
    let arr = Value::from_serde(&arena, &input);
    let f = arena.bump().alloc(FuncData::Native(&DOUBLE));
    let r = map_fn(&mut ctx, &[arr, Value::Function(f)]).unwrap();
    assert_eq!(r.to_json_string().unwrap(), "[2,4,6]");
    // partial application add(10, ?)
    let g = arena.bump().alloc(FuncData::Native(&ADD));
    let bound = arena.alloc_slice(&[Value::Number(10.0), crate::runtime::lambda::hole()]);
    let p = arena.bump().alloc(FuncData::Partial { target: Value::Function(g), args: bound });
    let r = map_fn(&mut ctx, &[arr, Value::Function(p)]).unwrap();
    assert_eq!(r.to_json_string().unwrap(), "[11,12,13]");
    // calling a non-function
    assert_eq!(ctx.call(Value::Null, &[]).unwrap_err().code, "T1006");
}

#[test]
fn sizes_and_traits() {
    assert_eq!(std::mem::size_of::<Value<'static>>(), 16);
    assert_eq!(std::mem::align_of::<Value<'static>>(), 8);
    fn ss<T: Send + Sync>() {}
    ss::<crate::runtime::Document>();
    ss::<crate::runtime::shape::EngineInner>();
    ss::<Value<'static>>();
}

// ---- ingest throughput (run with: cargo test --release ingest_throughput -- --ignored --nocapture)

fn gen_big(target_bytes: usize) -> String {
    let mut r = Rng(7);
    let mut s = String::with_capacity(target_bytes + 1024);
    s.push_str("{\"orders\":[");
    let mut first = true;
    let mut i = 0u64;
    while s.len() < target_bytes {
        if !first {
            s.push(',');
        }
        first = false;
        i += 1;
        let price = r.below(100000) as f64 / 100.0 + 0.01;
        s.push_str(&format!(
            "{{\"id\":{i},\"customer\":\"customer number {}\",\"active\":{},\"price\":{price},\"qty\":{},\"note\":\"line \\\"{}\\\" é\",\"tags\":[\"a\",\"bb\",\"ccc\"],\"addr\":{{\"city\":\"City{}\",\"zip\":\"{:05}\",\"geo\":[{},{}]}}}}",
            r.below(5000),
            r.below(2) == 0,
            r.below(20),
            r.below(1000),
            r.below(300),
            r.below(99999),
            r.below(90) as f64 + 0.25,
            r.below(180) as f64 - 90.5
        ));
    }
    s.push_str("]}");
    s
}

#[test]
#[ignore]
fn ingest_throughput() {
    let text = gen_big(10 * 1024 * 1024);
    let mb = text.len() as f64 / 1e6;
    let engine = Engine::new();
    // warm
    let _ = engine.parse_json(&text).unwrap();
    let _ = serde_json::from_slice::<J>(text.as_bytes()).unwrap();
    let time = |f: &mut dyn FnMut()| {
        let mut best = f64::MAX;
        for _ in 0..7 {
            let t = std::time::Instant::now();
            f();
            best = best.min(t.elapsed().as_secs_f64());
        }
        best
    };
    let t_doc = time(&mut || {
        let d = engine.parse_json(&text).unwrap();
        std::hint::black_box(&d);
    });
    let t_serde = time(&mut || {
        let v = serde_json::from_slice::<J>(text.as_bytes()).unwrap();
        std::hint::black_box(&v);
    });
    let doc = engine.parse_json(&text).unwrap();
    let t_ser = time(&mut || {
        let mut sink = std::io::sink();
        doc.root().write_json(&mut sink).unwrap();
    });
    let sv: J = serde_json::from_slice(text.as_bytes()).unwrap();
    let t_ser_serde = time(&mut || {
        serde_json::to_writer(std::io::sink(), &sv).unwrap();
    });
    println!("input: {mb:.1} MB, shapes: {}", engine.inner().shape_count());
    println!("ingest  Document     : {:7.1} ms  {:7.0} MB/s", t_doc * 1e3, mb / t_doc);
    println!("ingest  serde_json   : {:7.1} ms  {:7.0} MB/s", t_serde * 1e3, mb / t_serde);
    println!("write   Document     : {:7.1} ms  {:7.0} MB/s", t_ser * 1e3, mb / t_ser);
    println!("write   serde_json   : {:7.1} ms  {:7.0} MB/s", t_ser_serde * 1e3, mb / t_ser_serde);
    println!("doc arena bytes: {:.1} MB", doc.allocated_bytes() as f64 / 1e6);
}
