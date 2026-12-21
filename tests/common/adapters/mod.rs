//! Concrete adapters. Construct by name with [`make`].
use super::adapter::Adapter;
use std::sync::Arc;

pub mod jsonata_core_adapter;
pub mod jsonata_rust_adapter;
#[cfg(feature = "conformance-tests")]
pub mod ours;

/// Names accepted by [`make`] for the two existing Rust crates.
pub const CRATE_ADAPTERS: &[&str] = &["jsonata", "jsonata-core"];

pub fn make(name: &str) -> Option<Arc<dyn Adapter>> {
    match name {
        "jsonata" => Some(Arc::new(jsonata_rust_adapter::JsonataRust)),
        "jsonata-core" => Some(Arc::new(jsonata_core_adapter::JsonataCore)),
        #[cfg(feature = "conformance-tests")]
        "ours" => Some(Arc::new(ours::Ours::new())),
        _ => None,
    }
}
