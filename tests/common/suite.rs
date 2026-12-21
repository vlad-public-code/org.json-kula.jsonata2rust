//! Loads the vendored official suite exactly the way `jsonata/test/run-test-suite.js` does.
//!
//! * `groups/<group>/*.json` (only names ending in `.json`; `.jsonata` files are expression files);
//!   a file holds either one case object or an array of case objects;
//! * `expr` or `expr-file` (read from the group directory);
//! * `data` (any JSON, including `null`) wins; else `dataset: null` means "no input"; else the
//!   named file in `datasets/`;
//! * `bindings`, `timelimit`, `depth`;
//! * exactly one expectation, checked in the JS order: `undefinedResult`, `result`, `error`, `code`.
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub enum Expect {
    Undefined,
    Result(Value),
    /// `error`: an object whose entries must all be contained in the raised error.
    ErrorObject(serde_json::Map<String, Value>),
    /// `code` (+ optional `token`).
    Code {
        code: String,
        token: Option<String>,
    },
    /// Malformed case ("Nothing to test in this test case").
    Nothing,
}

#[derive(Clone, Debug)]
pub struct Case {
    /// `group/file.json` or `group/file.json#N` for array files.
    pub id: String,
    pub group: String,
    pub expr: Result<String, String>,
    /// `Err` = the dataset could not be resolved (a harness error, fails the case).
    pub data: Result<Option<Arc<Value>>, String>,
    pub bindings: Option<Value>,
    pub timelimit: Option<u64>,
    pub depth: Option<u64>,
    pub expect: Expect,
    /// The expectation also carried a `code` (used for compile-time errors, as in the JS runner).
    pub code_field: Option<String>,
}

pub struct Suite {
    pub root: PathBuf,
    pub groups: Vec<String>,
    pub case_files: usize,
    pub datasets: BTreeMap<String, Arc<Value>>,
    pub cases: Vec<Case>,
}

pub fn default_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("test-suite")
}

/// JS strings may hold lone UTF-16 surrogates; Rust strings (and serde_json) cannot. A lone
/// surrogate escape (backslash, `u`, `D800`) is therefore rewritten with the backslash itself
/// escaped: inside `expr` the JSONata string literal then still decodes to the lone surrogate in
/// the implementation under test (JSONata string literals support `\uXXXX`), and in any other
/// field it is just inert text. Valid surrogate pairs are left alone.
pub fn escape_lone_surrogates(text: &str) -> String {
    let b = text.as_bytes();
    let hex4 = |i: usize| -> Option<u32> {
        let h = text.get(i..i + 4)?;
        u32::from_str_radix(h, 16).ok()
    };
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut last = 0;
    while i < b.len() {
        if b[i] == b'\\' {
            if i + 1 < b.len() && b[i + 1] == b'u' {
                if let Some(c) = hex4(i + 2) {
                    let high = (0xD800..0xDC00).contains(&c);
                    let low = (0xDC00..0xE000).contains(&c);
                    if high {
                        let paired = b.get(i + 6) == Some(&b'\\')
                            && b.get(i + 7) == Some(&b'u')
                            && hex4(i + 8).map_or(false, |d| (0xDC00..0xE000).contains(&d));
                        if paired {
                            i += 12;
                            continue;
                        }
                    }
                    if high || low {
                        out.push_str(&text[last..i]);
                        out.push('\\');
                        last = i;
                        i += 6;
                        continue;
                    }
                }
            }
            i += 2; // any other escape pair, including an escaped backslash
        } else {
            i += 1;
        }
    }
    out.push_str(&text[last..]);
    out
}

fn read_json(path: &Path) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    serde_json::from_str(&escape_lone_surrogates(text)).map_err(|e| format!("Error reading {}: {e}", path.display()))
}

fn sorted_entries(dir: &Path) -> Vec<(String, PathBuf, bool)> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot list {}: {e}", dir.display()))
        .filter_map(|e| e.ok())
        .map(|e| {
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            (e.file_name().to_string_lossy().into_owned(), e.path(), is_dir)
        })
        .collect();
    v.sort();
    v
}

impl Suite {
    pub fn load_default() -> Suite {
        Suite::load(&default_root())
    }

    pub fn load(root: &Path) -> Suite {
        let mut datasets = BTreeMap::new();
        for (name, path, is_dir) in sorted_entries(&root.join("datasets")) {
            if is_dir {
                continue;
            }
            let v = read_json(&path).unwrap_or_else(|e| panic!("{e}"));
            datasets.insert(name.trim_end_matches(".json").to_string(), Arc::new(v));
        }
        let mut groups = Vec::new();
        let mut cases = Vec::new();
        let mut case_files = 0;
        for (gname, gpath, is_dir) in sorted_entries(&root.join("groups")) {
            if !is_dir || gname.ends_with(".json") {
                continue;
            }
            groups.push(gname.clone());
            for (fname, fpath, fdir) in sorted_entries(&gpath) {
                if fdir || !fname.ends_with(".json") {
                    continue;
                }
                case_files += 1;
                let id = format!("{gname}/{fname}");
                match read_json(&fpath) {
                    Ok(Value::Array(items)) => {
                        for (i, item) in items.iter().enumerate() {
                            cases.push(make_case(format!("{id}#{i}"), &gname, &gpath, item, &datasets));
                        }
                    }
                    Ok(item) => cases.push(make_case(id, &gname, &gpath, &item, &datasets)),
                    Err(e) => cases.push(Case {
                        id,
                        group: gname.clone(),
                        expr: Err(e),
                        data: Ok(None),
                        bindings: None,
                        timelimit: None,
                        depth: None,
                        expect: Expect::Nothing,
                        code_field: None,
                    }),
                }
            }
        }
        Suite { root: root.to_path_buf(), groups, case_files, datasets, cases }
    }
}

fn make_case(id: String, group: &str, gpath: &Path, tc: &Value, datasets: &BTreeMap<String, Arc<Value>>) -> Case {
    let expr = if let Some(f) = tc.get("expr-file").and_then(Value::as_str) {
        std::fs::read_to_string(gpath.join(f)).map_err(|e| format!("expr-file {f}: {e}"))
    } else {
        // JS: `testcase.expr` as is; a non-string expr would throw inside jsonata().
        match tc.get("expr") {
            Some(Value::String(s)) => Ok(s.clone()),
            other => Err(format!("case has no string expr: {other:?}")),
        }
    };
    // resolveDataset(): `data` in testcase -> it; dataset === null -> undefined; known dataset; else throw.
    let data = if let Some(d) = tc.get("data") {
        Ok(Some(Arc::new(d.clone())))
    } else {
        match tc.get("dataset") {
            Some(Value::Null) => Ok(None),
            Some(Value::String(n)) => match datasets.get(n) {
                Some(d) => Ok(Some(d.clone())),
                None => Err(format!("Unable to find dataset {n} among known datasets")),
            },
            _ => Err("Unable to find dataset undefined among known datasets".to_string()),
        }
    };
    let code_field = tc.get("code").and_then(Value::as_str).map(str::to_string);
    let expect = if tc.get("undefinedResult").is_some() {
        Expect::Undefined
    } else if let Some(r) = tc.get("result") {
        Expect::Result(r.clone())
    } else if let Some(e) = tc.get("error") {
        match e {
            Value::Object(m) => Expect::ErrorObject(m.clone()),
            _ => Expect::Nothing,
        }
    } else if let Some(c) = &code_field {
        Expect::Code { code: c.clone(), token: tc.get("token").and_then(Value::as_str).map(str::to_string) }
    } else {
        Expect::Nothing
    };
    Case {
        id,
        group: group.to_string(),
        expr,
        data,
        bindings: tc.get("bindings").cloned(),
        timelimit: tc.get("timelimit").and_then(Value::as_u64),
        depth: tc.get("depth").and_then(Value::as_u64),
        expect,
        code_field,
    }
}
