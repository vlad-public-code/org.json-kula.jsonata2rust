//! Verification infrastructure shared by the integration tests and the benchmarks.
//!
//! * `suite`    - loads the vendored official JSONata test suite (mirrors `run-test-suite.js`).
//! * `adapter`  - the `Adapter` trait: any implementation can be scored by the same runner.
//! * `deq`      - deep-equality with the semantics of chai's `deep.equal` on parsed JSON.
//! * `runner`   - evaluates cases (panic isolation + per-case timeout) and judges outcomes.
//! * `report`   - machine-readable JSON summary and text table.
//! * `isolate`  - child-process driver so a crate that aborts / overflows the stack is survivable.
//! * `adapters` - concrete adapters (`jsonata`, `jsonata-core`, and `ours` behind the `conformance-tests` feature).
#![allow(dead_code)]

pub mod adapter;
pub mod adapters;
pub mod deq;
pub mod isolate;
pub mod report;
pub mod runner;
pub mod suite;
