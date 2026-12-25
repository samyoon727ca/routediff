//! [Council] RouteDiff — replay-verified request diffs for ingress-nginx → Gateway API migrations

pub mod model;
pub mod yaml;

use model::{InputDiagnostic, Result, YamlDocument};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::Path;

pub const ACTIVE_MUTATIONS: &[&str] = &[
    #[cfg(feature = "mutation-casefold")]
    "mutation-casefold",
    #[cfg(feature = "mutation-segment")]
    "mutation-segment",
    #[cfg(feature = "mutation-offset")]
    "mutation-offset",
    #[cfg(feature = "mutation-fidelity")]
    "mutation-fidelity",
    #[cfg(feature = "mutation-stale")]
    "mutation-stale",
    #[cfg(feature = "mutation-re2")]
    "mutation-re2",
];

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

pub fn build_info() -> String {
    let muts = ACTIVE_MUTATIONS.join(",");
    let muts = if muts.is_empty() { "none" } else { &muts };
    format!("version: {}\nmutations: {muts}", version())
}

pub fn sha256_hex(b: &[u8]) -> String {
    let d = Sha256::digest(b);
    d.iter().map(|x| format!("{x:02x}")).collect()
}

/// Charter I9 exit codes (3 > 1 > 2 > 0, plus 64 for CLI/input errors).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExitCode {
    Equivalent = 0,
    Diverged = 1,
    Incomplete = 2,
    InternalError = 3,
    UsageOrInputError = 64,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct GatewayRef {
    pub namespace: String,
    pub name: String,
}

impl GatewayRef {
    pub fn parse(raw: &str) -> Result<Self> {
        let (ns, n) = raw.split_once('/').unwrap_or(("", ""));
        if !ns.is_empty() && !n.is_empty() && !n.contains('/') {
            return Ok(Self {
                namespace: ns.into(),
                name: n.into(),
            });
        }
        Err(InputDiagnostic::usage(format!("bad --gateway `{raw}`")))
    }
}

/// Minimal inventory payload loaded in slice 1a-i; full resource graph wires in slice 1a-ii.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InventoryResult {
    pub gateway: Option<GatewayRef>,
    pub old_documents: Vec<YamlDocument>,
    pub new_documents: Vec<YamlDocument>,
}

pub fn run_inventory(old: &Path, new: &Path, gw: Option<GatewayRef>) -> Result<InventoryResult> {
    Ok(InventoryResult {
        gateway: gw,
        old_documents: yaml::load_dir(old)?,
        new_documents: yaml::load_dir(new)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke_version() {
        assert_eq!(version(), "0.1.0");
    }
}
