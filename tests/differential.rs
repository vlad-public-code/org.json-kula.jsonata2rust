//! SPEC section 7: every specialised evaluation path against the generic closure reference
//! (`Engine::compile_reference`: no fast paths, no operand fusion) over missing / scalar / array
//! roots, array-valued fields, keep-singleton and negative / numeric indices.
use jsonata2rust::Engine;

#[path = "corpus/differential.rs"]
mod corpus;
use corpus::{EXPRS, INPUTS};

fn run(e: &jsonata2rust::Expression, input: &str) -> String {
    match e.evaluate_json(input) {
        Ok(s) => s,
        Err(err) => format!("ERR {}", err.code),
    }
}

#[test]
fn specialised_paths_equal_generic_reference() {
    let engine = Engine::new();
    let mut checked = 0usize;
    for ex in EXPRS {
        let fast = engine.compile(ex);
        let slow = engine.compile_reference(ex);
        match (fast, slow) {
            (Ok(f), Ok(s)) => {
                for inp in INPUTS {
                    let (a, b) = (run(&f, inp), run(&s, inp));
                    assert_eq!(a, b, "expr `{ex}` input {inp}");
                    checked += 1;
                }
            }
            (Err(a), Err(b)) => assert_eq!(a.code, b.code, "{ex}"),
            _ => panic!("compile outcome differs for `{ex}`"),
        }
    }
    eprintln!("differential: {checked} expression x input pairs compared");
    assert!(checked > 2000, "{checked}");
}

/// A "boolean" built-in replaced at run time (`Bindings::set_function`) by a native that answers
/// `true` for some items and a number, string or null for others: a statically boolean predicate
/// then switches to index semantics part-way through a step. The path kernel streams the accepted
/// items on at once, so it must take them back and redo the filter; the reference compiles every
/// predicate as a general one.
#[test]
fn boolean_predicate_shadowed_at_run_time() {
    use jsonata2rust::{api::Ctx, error::Result, Bindings, NativeFn, Scratch, Value};
    fn flaky<'a>(_c: &mut Ctx<'a>, a: &[Value<'a>]) -> Result<Value<'a>> {
        Ok(match a.first() {
            Some(Value::Number(n)) if *n == 3.0 => Value::Number(0.0),
            Some(Value::Number(n)) if *n == 0.0 => Value::Number(1.0),
            Some(Value::Number(n)) if *n == 7.5 => Value::Number(-1.0),
            Some(Value::String(_)) => Value::Null,
            Some(Value::Undefined) | None => Value::Undefined,
            Some(_) => Value::Bool(true),
        })
    }
    static FLAKY: NativeFn = NativeFn { name: "flaky", min_args: 0, max_args: u8::MAX, call: flaky };
    let exprs = [
        "w[$F(v)].u.t",
        "w.u[$F(t)].t",
        "w.u.t[$F($)]",
        "w[$F(v)].v",
        "w[0].u[$F(t)].t",
        "x[$F(y)].z",
        "x[$F(y)].y",
        "m[$F(k)].k",
        "items[$F(price)].name",
        "items[$F(qty)].price",
        "items.price[$F($)]",
        "b.c[$F(d)].d",
        "p.q[$F(r)].r",
    ];
    let engine = Engine::new();
    let mut sc = Scratch::new();
    let mut checked = 0usize;
    for (name, call) in
        [("exists", "$exists(#)"), ("not", "$not(#)"), ("boolean", "$boolean(#)"), ("contains", "$contains(#, \"x\")")]
    {
        let mut b = Bindings::new();
        b.set_function(name, &FLAKY);
        for ex in exprs {
            let (head, rest) = ex.split_once("$F(").unwrap();
            let (arg, tail) = rest.split_once(')').unwrap();
            let ex = format!("{head}{}{tail}", call.replace('#', arg));
            let fast = engine.compile(&ex).unwrap();
            let slow = engine.compile_reference(&ex).unwrap();
            for inp in INPUTS {
                let doc = engine.parse_json(inp).unwrap();
                let mut one = |e: &jsonata2rust::Expression| match e.evaluate_with(&doc, &b, &mut sc) {
                    Ok(v) => v.to_json_string().unwrap_or_else(|er| format!("WRITE-ERR {}", er.code)),
                    Err(er) => format!("ERR {}", er.code),
                };
                let (a, r) = (one(&fast), one(&slow));
                assert_eq!(a, r, "expr `{ex}` with ${name} bound, input {inp}");
                checked += 1;
            }
        }
    }
    assert!(checked > 1000, "{checked}");
}

#[test]
fn serde_input_equals_document_input() {
    let engine = Engine::new();
    let mut sc = jsonata2rust::Scratch::new();
    for ex in EXPRS {
        let Ok(e) = engine.compile(ex) else { continue };
        for inp in INPUTS {
            let doc = engine.parse_json(inp).unwrap();
            let js: serde_json::Value = serde_json::from_str(inp).unwrap();
            let mut a = Vec::new();
            let ra = match e.evaluate(&doc, &mut sc) {
                Ok(v) => match v.write_json(&mut a) {
                    Ok(()) => String::from_utf8(a).unwrap(),
                    Err(er) => format!("WRITE-ERR {}", er.code),
                },
                Err(er) => format!("ERR {}", er.code),
            };
            let mut b = Vec::new();
            let rb = match e.evaluate_serde(&js, &mut sc) {
                Ok(v) => match v.write_json(&mut b) {
                    Ok(()) => String::from_utf8(b).unwrap(),
                    Err(er) => format!("WRITE-ERR {}", er.code),
                },
                Err(er) => format!("ERR {}", er.code),
            };
            assert_eq!(ra, rb, "expr `{ex}` input {inp}");
        }
    }
}
