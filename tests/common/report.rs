//! Summary of a conformance run: machine-readable JSON plus a text table.
use super::runner::{CaseResult, Status};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;

pub struct Summary {
    pub adapter: String,
    pub suite_version: String,
    pub results: Vec<CaseResult>,
}

impl Summary {
    pub fn new(adapter: &str, results: Vec<CaseResult>) -> Summary {
        let v = std::fs::read_to_string(super::suite::default_root().join("VERSION")).unwrap_or_default();
        Summary {
            adapter: adapter.to_string(),
            suite_version: v.lines().next().unwrap_or("").trim().to_string(),
            results,
        }
    }
    pub fn total(&self) -> usize {
        self.results.len()
    }
    pub fn passed(&self) -> usize {
        self.results.iter().filter(|r| r.status == Status::Pass).count()
    }
    pub fn failed(&self) -> usize {
        self.total() - self.passed()
    }
    pub fn count(&self, s: Status) -> usize {
        self.results.iter().filter(|r| r.status == s).count()
    }
    pub fn failures(&self) -> impl Iterator<Item = &CaseResult> {
        self.results.iter().filter(|r| r.status != Status::Pass)
    }

    fn groups(&self) -> BTreeMap<&str, (usize, usize)> {
        let mut groups: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        for r in &self.results {
            let g = groups.entry(r.group.as_str()).or_default();
            g.1 += 1;
            if r.status == Status::Pass {
                g.0 += 1;
            }
        }
        groups
    }

    pub fn to_json(&self) -> serde_json::Value {
        json!({
            "adapter": self.adapter,
            "suite": self.suite_version,
            "total": self.total(),
            "passed": self.passed(),
            "failed": self.failed(),
            "by_status": {
                "fail": self.count(Status::Fail), "panic": self.count(Status::Panic),
                "timeout": self.count(Status::Timeout), "unsupported": self.count(Status::Unsupported),
                "crash": self.count(Status::Crash),
            },
            "groups": self.groups().iter()
                .map(|(g, (p, t))| (g.to_string(), json!({"passed": p, "total": t})))
                .collect::<serde_json::Map<_, _>>(),
            "failing_cases": self.failures()
                .map(|r| json!({"id": r.id, "status": r.status, "detail": r.detail}))
                .collect::<Vec<_>>(),
        })
    }

    pub fn write_json(&self, path: &Path) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(&self.to_json()).unwrap())
    }

    /// Text table: totals, per-group counts for groups with failures, then failing ids.
    pub fn text_table(&self, list_failures: bool) -> String {
        let mut s = format!(
            "== {} on {} ==\npassed {} / {}  (failed {}: fail {}, panic {}, timeout {}, unsupported {}, crash {})\n",
            self.adapter,
            self.suite_version,
            self.passed(),
            self.total(),
            self.failed(),
            self.count(Status::Fail),
            self.count(Status::Panic),
            self.count(Status::Timeout),
            self.count(Status::Unsupported),
            self.count(Status::Crash),
        );
        s.push_str(&format!("{:<34} {:>7} {:>7}\n", "group (with failures)", "passed", "total"));
        for (g, (p, t)) in self.groups() {
            if p != t {
                s.push_str(&format!("{g:<34} {p:>7} {t:>7}\n"));
            }
        }
        if list_failures {
            s.push_str("failing cases:\n");
            for r in self.failures() {
                s.push_str(&format!("  [{:?}] {}  {}\n", r.status, r.id, r.detail.lines().next().unwrap_or("")));
            }
        }
        s
    }
}
