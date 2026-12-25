//! Deterministic directory walker and multi-document YAML span loader.

use crate::model::{
    CanonicalValue as Cv, InputDiagnostic, Provenance as Pr, Result, SourceSpan, YamlDocument,
};
use saphyr::{MarkedYaml, Scalar, YamlData, YamlLoader};
use saphyr_parser::Parser;
use std::collections::BTreeMap;
use std::path::Path;
use std::{fmt, fs};
use walkdir::WalkDir;

const MAX_DEPTH: usize = 128;

fn io_err(path: &str, msg: impl fmt::Display) -> InputDiagnostic {
    let sp = SourceSpan::file_only(path);
    InputDiagnostic::with_span("UNREADABLE_INPUT", msg.to_string(), sp)
}

fn rel_str(root: &Path, p: &Path) -> String {
    let s = p.strip_prefix(root).unwrap_or(p).to_string_lossy();
    if s.is_empty() {
        root.display().to_string()
    } else {
        s.replace('\\', "/")
    }
}

/// Deterministically walks `root` for `.yaml`/`.yml` files and parses every
/// multi-document YAML stream with exact source spans.
pub fn load_dir(root: &Path) -> Result<Vec<YamlDocument>> {
    let label = root.display().to_string();
    if !fs::metadata(root).map_err(|e| io_err(&label, e))?.is_dir() {
        return Err(io_err(&label, "input path is not a directory"));
    }
    let mut files = Vec::new();
    for entry in WalkDir::new(root).follow_links(true) {
        let entry = entry.map_err(|e| {
            let p = e.path().map_or_else(|| label.clone(), |p| rel_str(root, p));
            io_err(&p, e)
        })?;
        let path = entry.path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if entry.file_type().is_file()
            && matches!(ext.to_ascii_lowercase().as_str(), "yaml" | "yml")
        {
            files.push((rel_str(root, path), path.to_path_buf()));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut docs = Vec::new();
    for (rel, path) in files {
        let text = fs::read_to_string(&path).map_err(|e| io_err(&rel, e))?;
        docs.extend(load_yaml_str(&rel, &text)?);
    }
    Ok(docs)
}

struct SourceIndex<'a>(&'a str, &'a [u8], Vec<usize>, Vec<usize>);

impl<'a> SourceIndex<'a> {
    fn new(file: &'a str, content: &'a str) -> Self {
        let mut c2b: Vec<usize> = content.char_indices().map(|(b, _)| b).collect();
        c2b.push(content.len());
        let mut ls = vec![0];
        ls.extend(content.match_indices('\n').map(|(i, _)| i + 1));
        Self(file, content.as_bytes(), c2b, ls)
    }

    fn span(&self, doc_index: usize, byte_start: usize, byte_end: usize) -> SourceSpan {
        let byte_end = byte_end.max(byte_start);
        let line = self.3.partition_point(|&s| s <= byte_start);
        let end_line = self.3.partition_point(|&s| s < byte_end).max(line);
        SourceSpan {
            file: self.0.into(),
            doc_index,
            byte_start,
            byte_end,
            line,
            end_line,
        }
    }

    fn convert(&self, node: &MarkedYaml<'_>, doc: usize, depth: usize) -> Result<(Cv, Pr)> {
        let byte = |ci: usize| self.2[ci.min(self.2.len() - 1)];
        let (start, raw_end) = (byte(node.span.start.index()), byte(node.span.end.index()));
        let sp = self.span(doc, start, raw_end);
        let fail = |c, m, s| Err(InputDiagnostic::with_span(c, m, s));
        let delim = self.1.get(raw_end).copied();
        let close = |d, fb| if delim == Some(d) { raw_end + 1 } else { fb };
        if depth >= MAX_DEPTH {
            return fail("UNSUPPORTED_YAML", "nesting depth exceeded", sp);
        }
        match &node.data {
            YamlData::Value(sc) => {
                let val = match sc {
                    Scalar::Null => Cv::Null,
                    Scalar::Boolean(b) => Cv::Bool(*b),
                    Scalar::Integer(n) => Cv::Int(*n),
                    Scalar::FloatingPoint(f) => Cv::String(f.to_string()),
                    Scalar::String(s) => Cv::String(s.to_string()),
                };
                Ok((val, Pr::Leaf(sp)))
            }
            YamlData::Sequence(xs) => {
                let (mut vals, mut provs) = (Vec::new(), Vec::new());
                for n in xs {
                    let (v, p) = self.convert(n, doc, depth + 1)?;
                    vals.push(v);
                    provs.push(p);
                }
                let last = provs.last().map_or(start, |p| p.span().byte_end);
                let sp = self.span(doc, start, close(b']', last));
                Ok((Cv::Seq(vals), Pr::Seq(sp, provs)))
            }
            YamlData::Mapping(map) => {
                let (mut vals, mut provs, mut last) = (BTreeMap::new(), BTreeMap::new(), start);
                for (kn, vn) in map {
                    let (kv, kp) = self.convert(kn, doc, depth + 1)?;
                    let key = match kv {
                        Cv::String(s) => s,
                        Cv::Int(n) => n.to_string(),
                        Cv::Bool(b) => b.to_string(),
                        Cv::Null => "null".into(),
                        _ => return fail("UNSUPPORTED_YAML", "non-scalar key", kp.span().clone()),
                    };
                    let (vv, vp) = self.convert(vn, doc, depth + 1)?;
                    let ks = kp.span().clone();
                    last = last.max(ks.byte_end).max(vp.span().byte_end);
                    vals.insert(key.clone(), vv);
                    if let Some((prev, _)) = provs.insert(key.clone(), (ks.clone(), vp)) {
                        let msg = format!("duplicate key `{key}`");
                        return Err(InputDiagnostic::new("DUPLICATE_KEY", msg, vec![prev, ks]));
                    }
                }
                let sp = self.span(doc, start, close(b'}', last));
                Ok((Cv::Map(vals), Pr::Map(sp, provs)))
            }
            YamlData::Tagged(_, inner) => self.convert(inner, doc, depth + 1),
            YamlData::BadValue | YamlData::Representation(..) | YamlData::Alias(_) => {
                fail("MALFORMED_YAML", "invalid or unresolved YAML node", sp)
            }
        }
    }
}

/// Parses a single YAML stream (possibly multi-document) into [`YamlDocument`]s.
pub fn load_yaml_str(file: &str, content: &str) -> Result<Vec<YamlDocument>> {
    let idx = SourceIndex::new(file, content);
    let mut loader = YamlLoader::<MarkedYaml>::default();
    let res = Parser::new_from_str(content).load(&mut loader, true);
    let err = res.err().or_else(|| loader.error().cloned());
    let raw = loader.into_documents();
    if let Some(e) = err {
        let i = e.marker().index().min(idx.2.len() - 1);
        let s = idx.2[i];
        let sp = idx.span(raw.len(), s, idx.2.get(i + 1).copied().unwrap_or(s));
        return Err(InputDiagnostic::with_span("MALFORMED_YAML", e.info(), sp));
    }
    let mut out = Vec::with_capacity(raw.len());
    for (doc, node) in raw.iter().enumerate() {
        let (canonical, provenance) = idx.convert(node, doc, 0)?;
        out.push(YamlDocument {
            canonical,
            provenance,
        });
    }
    Ok(out)
}
