//! Core model types: source spans, resource identity, canonical values,
//! separate provenance trees, and structured input diagnostics.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

pub type Result<T> = std::result::Result<T, InputDiagnostic>;

/// Byte- and line-accurate location of a YAML node or input error.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct SourceSpan {
    pub file: String,
    pub doc_index: usize,
    pub byte_start: usize,
    pub byte_end: usize,
    pub line: usize,
    pub end_line: usize,
}

impl SourceSpan {
    pub fn file_only(file: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            line: 1,
            end_line: 1,
            ..Self::default()
        }
    }
}

impl fmt::Display for SourceSpan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.file, self.line)?;
        if self.end_line != self.line {
            write!(f, "-{}", self.end_line)?;
        }
        let (d, s, e) = (self.doc_index, self.byte_start, self.byte_end);
        write!(f, " (doc {d}, bytes {s}..{e})")
    }
}

/// Canonical identity of a Kubernetes resource.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ResourceId {
    pub api_version: String,
    pub kind: String,
    pub namespace: Option<String>,
    pub name: String,
}

impl fmt::Display for ResourceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{} ", self.api_version, self.kind)?;
        if let Some(ns) = &self.namespace {
            write!(f, "{ns}/")?;
        }
        write!(f, "{}", self.name)
    }
}

/// Canonical YAML/JSON value with deterministic ordering and zero provenance.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CanonicalValue {
    Null,
    Bool(bool),
    Int(i64),
    String(String),
    Seq(Vec<CanonicalValue>),
    Map(BTreeMap<String, CanonicalValue>),
}

impl CanonicalValue {
    pub fn digest_sha256(&self) -> String {
        let json = serde_json::to_string(self).expect("canonical JSON");
        crate::sha256_hex(json.as_bytes())
    }
}

/// Provenance tree stored separately from [`CanonicalValue`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Provenance {
    Leaf(SourceSpan),
    Seq(SourceSpan, Vec<Provenance>),
    Map(SourceSpan, BTreeMap<String, (SourceSpan, Provenance)>),
}

impl Provenance {
    pub fn span(&self) -> &SourceSpan {
        match self {
            Self::Leaf(s) | Self::Seq(s, _) | Self::Map(s, _) => s,
        }
    }
}

/// A parsed YAML document whose canonical content and provenance are stored separately.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct YamlDocument {
    pub canonical: CanonicalValue,
    pub provenance: Provenance,
}

/// Structured exit-64 diagnostic with zero, one, or more source spans.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputDiagnostic {
    pub code: String,
    pub message: String,
    pub spans: Vec<SourceSpan>,
}

impl InputDiagnostic {
    pub fn new(code: &str, msg: impl Into<String>, spans: Vec<SourceSpan>) -> Self {
        Self {
            code: code.into(),
            message: msg.into(),
            spans,
        }
    }

    pub fn with_span(code: &str, msg: impl Into<String>, span: SourceSpan) -> Self {
        Self::new(code, msg, vec![span])
    }

    pub fn usage(msg: impl Into<String>) -> Self {
        Self::new("CLI_USAGE", msg, Vec::new())
    }
}

impl fmt::Display for InputDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "error[{}]: {}", self.code, self.message)?;
        self.spans.iter().try_for_each(|s| write!(f, "\n  at {s}"))
    }
}

impl std::error::Error for InputDiagnostic {}
