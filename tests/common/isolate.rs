//! Process-level isolation: score an adapter in a child process (a re-exec of the current test
//! binary), so a crate that aborts, overflows the stack or spins forever costs one case, not the run.
//!
//! Protocol: the child evaluates cases `from..` of the (filtered) suite and prints one line
//! `@@{"idx":N,"result":{..}}` per finished case, then `@@DONE`. If it dies before `@@DONE`, the
//! parent records the in-flight case as `Crash` and restarts the child just after it. A child that
//! hits a per-case timeout exits with code 77 after reporting it (the hung worker thread is
//! thereby reaped); the parent then simply restarts after that case.
use super::adapters;
use super::runner::{default_timeout, quiet_panics, run_case, CaseResult, Status};
use super::suite::Suite;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

pub const TIMEOUT_EXIT: i32 = 77;

#[derive(Serialize, Deserialize)]
struct Line {
    idx: usize,
    result: CaseResult,
}

/// Child side. Never returns.
pub fn child_main(adapter_name: &str, from: usize, filter: Option<&str>) -> ! {
    quiet_panics();
    let adapter = adapters::make(adapter_name).unwrap_or_else(|| panic!("unknown adapter {adapter_name}"));
    let suite = Suite::load_default();
    let timeout = default_timeout();
    let out = std::io::stdout();
    for (idx, case) in suite.cases.iter().filter(|c| filter.map_or(true, |f| c.id.contains(f))).enumerate() {
        if idx < from {
            continue;
        }
        let result = run_case(&adapter, case, timeout);
        let timed_out = result.status == Status::Timeout;
        let line = serde_json::to_string(&Line { idx, result }).unwrap();
        let mut o = out.lock();
        let _ = writeln!(o, "@@{line}");
        let _ = o.flush();
        drop(o);
        if timed_out {
            std::process::exit(TIMEOUT_EXIT);
        }
    }
    let mut o = out.lock();
    let _ = writeln!(o, "@@DONE");
    let _ = o.flush();
    std::process::exit(0);
}

/// Parent side: run the whole (filtered) suite for `adapter_name` through child processes.
/// `exe_args_prefix` are the arguments that make the test binary enter its child mode
/// (see `tests/crates_conformance.rs`); `--child <adapter> --from N [--filter F]` is appended.
pub fn run_isolated(adapter_name: &str, filter: Option<&str>) -> Vec<CaseResult> {
    let suite = Suite::load_default();
    let cases: Vec<_> = suite.cases.iter().filter(|c| filter.map_or(true, |f| c.id.contains(f))).collect();
    let exe = std::env::current_exe().expect("current_exe");
    let mut results: Vec<Option<CaseResult>> = vec![None; cases.len()];
    let mut start = 0usize;
    while start < cases.len() {
        let mut cmd = Command::new(&exe);
        cmd.arg("--child").arg(adapter_name).arg("--from").arg(start.to_string());
        if let Some(f) = filter {
            cmd.arg("--filter").arg(f);
        }
        let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("spawn child");
        let rd = BufReader::new(child.stdout.take().unwrap());
        let mut next = start;
        let mut done = false;
        for line in rd.lines().map_while(Result::ok) {
            if line == "@@DONE" {
                done = true;
            } else if let Some(js) = line.strip_prefix("@@") {
                if let Ok(l) = serde_json::from_str::<Line>(js) {
                    next = l.idx + 1;
                    results[l.idx] = Some(l.result);
                }
            }
        }
        let status = child.wait().expect("wait");
        if done {
            break;
        }
        if status.code() == Some(TIMEOUT_EXIT) {
            start = next;
            continue;
        }
        // The child died while evaluating case `next`.
        if next < cases.len() {
            let c = cases[next];
            results[next] = Some(CaseResult {
                id: c.id.clone(),
                group: c.group.clone(),
                status: Status::Crash,
                detail: format!("process died: {status}"),
                micros: 0,
            });
            start = next + 1;
        } else {
            break;
        }
    }
    cases
        .iter()
        .zip(results)
        .map(|(c, r)| {
            r.unwrap_or_else(|| CaseResult {
                id: c.id.clone(),
                group: c.group.clone(),
                status: Status::Crash,
                detail: "never reported".into(),
                micros: 0,
            })
        })
        .collect()
}
