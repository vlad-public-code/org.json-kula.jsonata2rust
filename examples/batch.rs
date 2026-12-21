//! Run one JSONata expression over a batch of JSON inputs.
//!
//! ```text
//! cargo run --release --example batch -- '<expression | @file>' [options] [input ...]
//!
//!   input        a .json file (one input), a .ndjson/.jsonl file (one input per line),
//!                or `-` / nothing: NDJSON on standard input
//!   -b name=json bind $name to a JSON value (repeatable), e.g. -b vat=0.25
//!   -p           pretty-print results
//! ```
//!
//! One result line is printed per input, in order (an `undefined` result prints an empty line).
//! A failing input reports `input <n> (<source>): <code> <message>` on stderr, prints an empty
//! line, and the process exits with status 1 once the batch is done.
//!
//! Examples:
//!
//! ```text
//! echo '{"a":1}
//! {"a":2}' | cargo run --release --example batch -- '$sum(a) * $k' -b k=10
//! cargo run --release --example batch -- '@query.jsonata' orders1.json orders2.json
//! ```
//!
//! The pattern worth copying: the `Engine` and the compiled `Expression` are created once, the
//! `Scratch` is created once per thread and reused for every input, so after warm-up an
//! evaluation takes (almost) nothing from the system allocator.

use std::fs;
use std::io::{self, BufRead, BufWriter, Write};
use std::process::ExitCode;

use jsonata2rust::{Engine, Scratch};

struct Args {
    expression: String,
    bindings: Vec<(String, serde_json::Value)>,
    inputs: Vec<String>,
    pretty: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let first = it.next().ok_or("missing expression (see the header of examples/batch.rs)")?;
    let expression = match first.strip_prefix('@') {
        Some(path) => fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?,
        None => first,
    };
    let (mut bindings, mut inputs, mut pretty) = (Vec::new(), Vec::new(), false);
    while let Some(a) = it.next() {
        match a.as_str() {
            "-p" => pretty = true,
            "-b" => {
                let spec = it.next().ok_or("-b needs name=json")?;
                let (name, json) = spec.split_once('=').ok_or("-b needs name=json")?;
                let value = serde_json::from_str(json).map_err(|e| format!("-b {name}: {e}"))?;
                bindings.push((name.to_string(), value));
            }
            _ => inputs.push(a),
        }
    }
    if inputs.is_empty() {
        inputs.push("-".into());
    }
    Ok(Args { expression, bindings, inputs, pretty })
}

/// One input per non-empty line.
fn ndjson(source: &str, reader: &mut dyn BufRead, n: &mut usize, f: &mut dyn FnMut(String, &str)) -> io::Result<()> {
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        if line.trim().is_empty() {
            continue;
        }
        *n += 1;
        f(format!("{n} ({source})"), line.trim_end());
    }
}

/// Calls `f(label, json_text)` for every input of the batch.
fn for_each_input(inputs: &[String], mut f: impl FnMut(String, &str)) -> io::Result<()> {
    let mut n = 0usize;
    for input in inputs {
        if input == "-" {
            ndjson("stdin", &mut io::stdin().lock(), &mut n, &mut f)?;
        } else if input.ends_with(".ndjson") || input.ends_with(".jsonl") {
            ndjson(input, &mut io::BufReader::new(fs::File::open(input)?), &mut n, &mut f)?;
        } else {
            let text = fs::read_to_string(input)?;
            n += 1;
            f(format!("{n} ({input})"), &text);
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };

    // once per process, once per expression
    let engine = Engine::new();
    let expr = match engine.compile(&args.expression) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("{}: {}", e.code, e.message);
            return ExitCode::from(2);
        }
    };
    let mut bindings = expr.bindings();
    for (name, value) in &args.bindings {
        if let Err(e) = bindings.set(name, value) {
            eprintln!("-b {name}: {}", e.message);
            return ExitCode::from(2);
        }
    }

    let mut scratch = Scratch::new(); // once per thread, reused for every input
    let mut out = BufWriter::new(io::stdout().lock());
    let (mut ok, mut failed) = (0usize, 0usize);

    let io_result = for_each_input(&args.inputs, |label, text| {
        // input text -> Document (interned keys, shared shapes), then evaluate
        let result = engine.parse_json(text).and_then(|doc| {
            // the result borrows `doc` and `scratch`: write it out before the next input
            let value = expr.evaluate_with(&doc, &bindings, &mut scratch)?;
            if args.pretty {
                value.write_json_opts(&mut out, jsonata2rust::JsonOptions::default().with_indent(2))
            } else {
                value.write_json(&mut out)
            }
        });
        match result {
            Ok(()) => ok += 1,
            Err(e) => {
                failed += 1;
                eprintln!("input {label}: {} {}", e.code, e.message);
            }
        }
        let _ = out.write_all(b"\n");
    });
    let _ = out.flush();

    if let Err(e) = io_result {
        eprintln!("error: {e}");
        return ExitCode::from(2);
    }
    eprintln!("{ok} ok, {failed} failed");
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}
