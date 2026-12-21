//! Adapter for `jsonata` 0.0.0 (johanventer/jsonata-rust): input is JSON *text*, values live in a
//! bumpalo arena.
use crate::common::adapter::{Adapter, CaseOpts, Outcome};
use bumpalo::Bump;
use jsonata_rust::value::ArrayFlags;
use jsonata_rust::{JsonAta, Value};
use serde_json::Value as Json;

pub struct JsonataRust;

pub fn to_arena<'a>(arena: &'a Bump, j: &Json) -> &'a Value<'a> {
    match j {
        Json::Null => Value::null(arena),
        Json::Bool(b) => Value::bool(arena, *b),
        Json::Number(n) => Value::number(arena, n.as_f64().unwrap_or(0.0)),
        Json::String(s) => Value::string(arena, s.as_str()),
        Json::Array(a) => {
            let v = Value::array_with_capacity(arena, a.len(), ArrayFlags::empty());
            for x in a {
                v.push(to_arena(arena, x));
            }
            v
        }
        Json::Object(o) => {
            let v = Value::object_with_capacity(arena, o.len());
            for (k, x) in o {
                v.insert(k, to_arena(arena, x));
            }
            v
        }
    }
}

impl Adapter for JsonataRust {
    fn name(&self) -> &'static str {
        "jsonata"
    }

    fn eval_case(&self, expr: &str, data: Option<&Json>, bindings: Option<&Json>, opts: &CaseOpts) -> Outcome {
        let arena = Bump::new();
        let ja = match JsonAta::new(expr, &arena) {
            Ok(j) => j,
            Err(e) => return err(e),
        };
        if let Some(Json::Object(b)) = bindings {
            for (k, v) in b {
                ja.assign_var(k, to_arena(&arena, v));
            }
        }
        let input = data.map(|d| d.to_string());
        match ja.evaluate_timeboxed(
            input.as_deref(),
            opts.depth.map(|d| d as usize),
            opts.timelimit_ms.map(|t| t as usize),
        ) {
            Ok(v) if v.is_undefined() => Outcome::Undefined,
            Ok(v) => Outcome::Result(v.serialize(false)),
            Err(e) => err(e),
        }
    }
}

fn err(e: jsonata_rust::Error) -> Outcome {
    Outcome::Error { code: Some(e.code().to_string()), token: None, message: Some(e.to_string()) }
}
