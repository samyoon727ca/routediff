//! Core model types: spans, resource identities, canonical values, and diagnostics.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use sha2::{Digest, Sha256};

/// Process exit codes defined by `CHARTER.md` I9 (precedence: `64 > 3 > 1 > 2 > 0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ExitCode {
    Equivalent = 0,
    Diverged = 1,
    Incomplete = 2,
    ModelBug = 3,
    InputOrUsage = 64,
}

impl ExitCode {
    pub const fn code(self) -> u8 {
        self as u8
    }

    pub const fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Self::InputOrUsage, _) | (_, Self::InputOrUsage) => Self::InputOrUsage,
            (Self::ModelBug, _) | (_, Self::ModelBug) => Self::ModelBug,
            (Self::Diverged, _) | (_, Self::Diverged) => Self::Diverged,
            (Self::Incomplete, _) | (_, Self::Incomplete) => Self::Incomplete,
            (Self::Equivalent, Self::Equivalent) => Self::Equivalent,
        }
    }
}

/// Source provenance span for a YAML document or node (byte offsets, 1-based lines).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Span {
    pub file: String,
    pub doc_index: usize,
    pub byte_start: usize,
    pub byte_end: usize,
    pub line: usize,
    pub end_line: usize,
}

impl Span {
    pub fn from_yaml(file: &str, doc_index: usize, src: &str, s: saphyr_parser::Span) -> Self {
        let at = |n| src.char_indices().nth(n).map_or(src.len(), |(b, _)| b);
        let (byte_start, line) = (at(s.start.index()), s.start.line().max(1));
        let (byte_end, end_line) = (at(s.end.index()).max(byte_start), s.end.line().max(line));
        Self {
            file: file.into(),
            doc_index,
            byte_start,
            byte_end,
            line,
            end_line,
        }
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.line == self.end_line {
            write!(f, "{}:{}", self.file, self.line)
        } else {
            write!(f, "{}:{}-{}", self.file, self.line, self.end_line)
        }
    }
}

/// Canonical identity of a Kubernetes manifest resource.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ResourceId {
    pub api_version: String,
    pub kind: String,
    pub namespace: Option<String>,
    pub name: String,
}

impl fmt::Display for ResourceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (av, kind, name) = (&self.api_version, &self.kind, &self.name);
        match &self.namespace {
            Some(ns) => write!(f, "{kind} {ns}/{name} ({av})"),
            None => write!(f, "{kind} {name} ({av})"),
        }
    }
}

/// Explicit `namespace/name` Gateway selector passed via `--gateway`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct GatewayRef {
    pub namespace: String,
    pub name: String,
}

impl GatewayRef {
    pub fn parse(raw: &str) -> Result<Self, Diagnostic> {
        let an = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
        let lbl = |s: &str| {
            let b = s.as_bytes();
            (1..=63).contains(&b.len())
                && an(b[0])
                && an(b[b.len() - 1])
                && b.iter().all(|&c| an(c) || c == b'-')
        };
        let ok = |(a, b): &(&str, &str)| lbl(a) && b.len() <= 253 && b.split('.').all(lbl);
        let err = || Diagnostic::usage_error(format!("invalid --gateway `{raw}`"));
        let (ns, name) = raw.split_once('/').filter(ok).ok_or_else(err)?;
        Ok(Self {
            namespace: ns.into(),
            name: name.into(),
        })
    }
}

/// Lossless IEEE-754 `f64` wrapper preserving exact bit patterns and `total_cmp` order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CanonicalFloat(u64);

impl CanonicalFloat {
    pub fn from_f64(v: f64) -> Self {
        Self(v.to_bits())
    }
    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }
    pub fn to_f64(self) -> f64 {
        f64::from_bits(self.0)
    }
    pub const fn to_bits(self) -> u64 {
        self.0
    }
}

impl Ord for CanonicalFloat {
    fn cmp(&self, other: &Self) -> Ordering {
        self.to_f64().total_cmp(&other.to_f64())
    }
}
impl PartialOrd for CanonicalFloat {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl fmt::Display for CanonicalFloat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.to_f64() {
            v if v.is_nan() => write!(
                f,
                "{}nan(0x{:016x})",
                if self.0 >> 63 != 0 { "-" } else { "" },
                self.0
            ),
            v if v.is_infinite() => f.write_str(if v.is_sign_negative() { "-inf" } else { "inf" }),
            _ if self.0 == (-0.0_f64).to_bits() => f.write_str("-0.0"),
            _ if self.0 == 0.0_f64.to_bits() => f.write_str("0.0"),
            v => write!(f, "{v:?}"),
        }
    }
}
impl Serialize for CanonicalFloat {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!("0x{:016x}:{self}", self.0))
    }
}
impl<'de> Deserialize<'de> for CanonicalFloat {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        let err = serde::de::Error::custom;
        let Some((h, repr)) = raw.strip_prefix("0x").and_then(|s| s.split_once(':')) else {
            return Err(err("invalid float encoding"));
        };
        if h.len() != 16 || !h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Err(err("invalid float hex"));
        }
        let v = Self(u64::from_str_radix(h, 16).map_err(serde::de::Error::custom)?);
        if repr != v.to_string() {
            return Err(err("float repr mismatch"));
        }
        Ok(v)
    }
}

/// Provenance-bearing canonical node: `span` is stored separately from identity,
/// ordering, hashing, and canonical serialization.
#[derive(Debug, Clone)]
pub struct Node {
    pub value: CanonicalValue,
    pub span: Option<Span>,
}

impl Node {
    pub fn to_canonical_json(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string(self)
    }
}
impl PartialEq for Node {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}
impl Eq for Node {}
impl PartialOrd for Node {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Node {
    fn cmp(&self, other: &Self) -> Ordering {
        self.value.cmp(&other.value)
    }
}
impl Hash for Node {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.value.hash(state);
    }
}
impl Serialize for Node {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.value.serialize(s)
    }
}

/// Canonical value enum with deterministic `Eq`, `Ord`, `Hash`, and JSON serialization.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CanonicalValue {
    Null,
    Bool(bool),
    Int(i128),
    Float(CanonicalFloat),
    String(String),
    Seq(Vec<Node>),
    Map(#[serde(serialize_with = "serialize_map")] BTreeMap<Node, Node>),
}

fn serialize_map<S: Serializer>(map: &BTreeMap<Node, Node>, s: S) -> Result<S::Ok, S::Error> {
    s.collect_seq(map.iter())
}

/// Structured diagnostic formatted with source spans and `CHARTER.md` I9 exit codes.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Diagnostic {
    pub code: String,
    pub exit_code: ExitCode,
    pub message: String,
    pub spans: Vec<Span>,
}

impl Diagnostic {
    pub fn new(code: &str, exit: ExitCode, msg: impl Into<String>, mut spans: Vec<Span>) -> Self {
        spans.sort();
        spans.dedup();
        Self {
            code: code.into(),
            exit_code: exit,
            message: msg.into(),
            spans,
        }
    }
    pub fn input_error(code: &str, msg: impl Into<String>, spans: Vec<Span>) -> Self {
        Self::new(code, ExitCode::InputOrUsage, msg, spans)
    }
    pub fn usage_error(msg: impl Into<String>) -> Self {
        Self::new("CLI_USAGE", ExitCode::InputOrUsage, msg, Vec::new())
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (code, exit, msg) = (&self.code, self.exit_code.code(), &self.message);
        write!(f, "error[{code}] (exit {exit}): {msg}")?;
        for s in &self.spans {
            let (d, a, b) = (s.doc_index, s.byte_start, s.byte_end);
            write!(f, "\n  at {s} (doc {d}, bytes {a}..{b})")?;
        }
        Ok(())
    }
}

impl std::error::Error for Diagnostic {}

/// Computes a lowercase hexadecimal SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(64);
    for b in Sha256::digest(bytes) {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

#[cfg(test)]
mod tests;
