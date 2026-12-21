//! Loads benches/fixtures/cases.json (shared with the Java and JS port harnesses).
use serde_json::Value;
use std::path::PathBuf;

#[allow(dead_code)]
pub struct Case {
    pub id: String,
    pub group: String,
    pub desc: String,
    pub expr: String,
    pub input_bytes: Vec<u8>,
    pub input_json: Value,
    /// `None` = the reference implementation produced `undefined`.
    pub expected: Option<Value>,
}

impl Case {
    /// Criterion group name (no path separators).
    pub fn group_name(&self) -> String {
        self.id.replace('/', ".")
    }
    pub fn input_str(&self) -> &str {
        std::str::from_utf8(&self.input_bytes).expect("fixture input is UTF-8")
    }
}

pub fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("benches").join("fixtures")
}

pub fn load_cases() -> Vec<Case> {
    let dir = fixtures_dir();
    let list: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("cases.json")).unwrap()).unwrap();
    list.as_array()
        .unwrap()
        .iter()
        .map(|c| {
            let id = c["id"].as_str().unwrap().to_string();
            let expr = match c.get("expr_file").and_then(Value::as_str) {
                Some(f) => std::fs::read_to_string(dir.join(f)).unwrap().replace("\r\n", "\n"),
                None => c["expr"].as_str().unwrap().to_string(),
            };
            let input_bytes = std::fs::read(dir.join("inputs").join(format!("{}.json", c["input"].as_str().unwrap()))).unwrap();
            let input_json = serde_json::from_slice(&input_bytes).unwrap();
            let exp = std::fs::read_to_string(dir.join("expected").join(format!("{}.json", id.replace('/', "__"))))
                .unwrap_or_else(|_| panic!("missing expected output for {id}; run `node benches/ports/bench_js.js --lib ref --write-expected`"));
            Case {
                group: c["group"].as_str().unwrap().to_string(),
                desc: c["desc"].as_str().unwrap_or("").to_string(),
                expected: if exp.is_empty() { None } else { Some(serde_json::from_str(&exp).unwrap()) },
                id,
                expr,
                input_bytes,
                input_json,
            }
        })
        .collect()
}
