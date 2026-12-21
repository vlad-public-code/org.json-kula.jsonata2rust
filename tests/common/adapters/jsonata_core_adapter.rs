//! Adapter for `jsonata-core` 2.2.14 (txjmb/jsonata-core): input is a `JValue` tree.
use crate::common::adapter::{Adapter, CaseOpts, Outcome};
use jsonata_core::evaluator::{error_code_prefix, Context, Evaluator, EvaluatorOptions};
use jsonata_core::parser::{self, ParserError};
use jsonata_core::value::JValue;
use serde_json::Value as Json;

pub struct JsonataCore;

fn parse_err(e: &ParserError) -> Outcome {
    let msg = e.to_string();
    let code = match e {
        ParserError::Coded { code, .. } => Some(code.to_string()),
        _ => error_code_prefix(&msg).map(str::to_string),
    };
    Outcome::Error { code, token: None, message: Some(msg) }
}

impl Adapter for JsonataCore {
    fn name(&self) -> &'static str {
        "jsonata-core"
    }

    fn eval_case(&self, expr: &str, data: Option<&Json>, bindings: Option<&Json>, opts: &CaseOpts) -> Outcome {
        let ast = match parser::parse(expr) {
            Ok(a) => a,
            Err(e) => return parse_err(&e),
        };
        let mut ctx = Context::new();
        if let Some(Json::Object(b)) = bindings {
            for (k, v) in b {
                ctx.bind(k.clone(), JValue::from(v.clone()));
            }
        }
        let options = EvaluatorOptions {
            timeout_ms: opts.timelimit_ms,
            max_stack_depth: opts.depth.map(|d| d as usize),
            ..EvaluatorOptions::default()
        };
        let input = match data {
            Some(d) => JValue::from(d.clone()),
            None => JValue::Undefined,
        };
        let mut ev = Evaluator::with_options(ctx, options);
        match ev.evaluate(&ast, &input) {
            Ok(JValue::Undefined) => Outcome::Undefined,
            Ok(v) => match v.to_json_string() {
                Ok(s) => Outcome::Result(s),
                Err(e) => Outcome::Error { code: None, token: None, message: Some(format!("serialise: {e}")) },
            },
            Err(e) => Outcome::Error {
                code: e.code().map(str::to_string),
                token: None,
                message: Some(e.message().to_string()),
            },
        }
    }
}
