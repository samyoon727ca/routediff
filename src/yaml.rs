//! Hardened multi-document YAML span loader and deterministic directory walker.

use std::path::{Path, PathBuf};
use std::{collections::BTreeMap, ffi::OsStr, fmt::Display, fs};

use saphyr_parser::{Event, Parser, ScalarStyle, ScanError, Tag};

use crate::model::{CanonicalFloat, CanonicalValue as CV, Diagnostic, Node, Span};

/// Maximum allowed YAML collection nesting depth (mappings and sequences combined).
pub const MAX_NESTING_DEPTH: usize = 64;
const MAX_ALIAS_EXPANSIONS: usize = 1024;
const MAX_ALIAS_BYTES: usize = 1024 * 1024;

/// A parsed YAML document with its relative file path, 0-based `doc_index`,
/// exact source span, and optional root node (`None` for empty documents).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedDocument {
    pub file: String,
    pub doc_index: usize,
    pub span: Span,
    pub root: Option<Node>,
}

/// Deterministically walks `root` for `.yaml` / `.yml` files in canonical sorted order,
/// rejecting symlinks, non-UTF-8 paths, unreadable inputs, invalid UTF-8, and malformed YAML.
pub fn load_dir(root: &Path) -> Result<Vec<LoadedDocument>, Diagnostic> {
    let io = |f: &str, e: std::io::Error| fs_err("INPUT_IO_ERROR", f, e);
    let sym = |f: &str| fs_err("SYMLINK_REJECTED", f, "symlink not allowed");
    let to_utf8 = |pre: &str, name: &OsStr| {
        if let Some(s) = name.to_str() {
            return Ok(format!("{pre}{s}"));
        }
        let lossy = format!("{pre}{}", name.to_string_lossy());
        Err(fs_err("NON_UTF8_PATH", &lossy, "non-UTF-8 path"))
    };
    let root_lbl = to_utf8("", root.as_os_str())?;
    let root_p: PathBuf = root.components().collect();
    let meta = fs::symlink_metadata(&root_p).map_err(|e| io(&root_lbl, e))?;
    match (meta.file_type().is_symlink(), meta.is_dir()) {
        (true, _) => return Err(sym(&root_lbl)),
        (_, false) => return Err(fs_err("INPUT_NOT_DIR", &root_lbl, "expected directory")),
        _ => {}
    }
    let (mut files, mut dirs) = (Vec::new(), vec![(root_p, String::new())]);
    while let Some((dir, rel_dir)) = dirs.pop() {
        let lbl = rel_dir.strip_suffix('/').unwrap_or(&root_lbl);
        let rd = fs::read_dir(&dir).map_err(|e| io(lbl, e))?;
        let mut entries: Vec<_> = rd.collect::<Result<_, _>>().map_err(|e| io(lbl, e))?;
        entries.sort_by_key(fs::DirEntry::file_name);
        let mut subs = Vec::new();
        for entry in entries {
            let (rel, path) = (to_utf8(&rel_dir, &entry.file_name())?, entry.path());
            let m = fs::symlink_metadata(&path).map_err(|e| io(&rel, e))?;
            let ext = path.extension().and_then(OsStr::to_str);
            match (m.file_type().is_symlink(), m.is_dir(), m.is_file()) {
                (true, _, _) => return Err(sym(&rel)),
                (_, true, _) => subs.push((path, format!("{rel}/"))),
                (_, _, true) if matches!(ext, Some("yaml" | "yml")) => files.push((rel, path)),
                (_, _, true) => {}
                _ => return Err(fs_err("UNSUPPORTED_FILE_TYPE", &rel, "non-regular file")),
            }
        }
        dirs.extend(subs.into_iter().rev());
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut docs = Vec::new();
    for (rel, path) in files {
        let raw = fs::read(&path).map_err(|e| io(&rel, e))?;
        let src = std::str::from_utf8(&raw).map_err(|e| {
            let a = e.valid_up_to();
            let b = a + e.error_len().unwrap_or(raw.len() - a);
            let l = line_starts(&raw[..a]).len();
            let sp = mk_span(&rel, 0, a, b, l, l);
            err("INVALID_UTF8", format!("{rel}: {e}"), sp)
        })?;
        docs.extend(parse_yaml_str(&rel, src)?);
    }
    Ok(docs)
}

fn mk_span(f: &str, d: usize, a: usize, b: usize, line: usize, end_line: usize) -> Span {
    Span {
        file: f.into(),
        doc_index: d,
        byte_start: a,
        byte_end: b,
        line,
        end_line,
    }
}

fn err(code: &str, msg: impl Into<String>, sp: Span) -> Diagnostic {
    Diagnostic::input_error(code, msg, vec![sp])
}

fn fs_err(code: &str, f: &str, msg: impl Display) -> Diagnostic {
    err(code, format!("{f}: {msg}"), mk_span(f, 0, 0, 0, 1, 1))
}

struct SrcIdx<'a> {
    src: &'a str,
    bytes: Vec<usize>,
    lines: Vec<usize>,
}

fn line_starts(b: &[u8]) -> Vec<usize> {
    let (mut lines, mut i) = (vec![0], 0);
    while i < b.len() {
        let nl = b[i] == b'\n' || b[i] == b'\r';
        i += 1 + usize::from(b[i] == b'\r' && b.get(i + 1) == Some(&b'\n'));
        if nl {
            lines.push(i);
        }
    }
    lines
}

impl<'a> SrcIdx<'a> {
    fn new(src: &'a str) -> Self {
        let mut bytes: Vec<_> = src.char_indices().map(|(b, _)| b).collect();
        bytes.push(src.len());
        Self {
            src,
            bytes,
            lines: line_starts(src.as_bytes()),
        }
    }

    fn at(&self, ch: usize) -> usize {
        self.bytes[ch.min(self.bytes.len() - 1)]
    }

    fn line(&self, byte: usize) -> usize {
        self.lines.partition_point(|&s| s <= byte)
    }

    fn span(&self, f: &str, d: usize, a: usize, b: usize) -> Span {
        let (b, l1) = (b.max(a), self.line(a));
        let l2 = if b > a { self.line(b - 1) } else { l1 };
        mk_span(f, d, a, b, l1, l2)
    }

    fn scan_err(&self, f: &str, d: usize, e: &ScanError) -> Diagnostic {
        let a = self.at(e.marker().index());
        let s = &self.src[a..];
        let b = a + match s.chars().next() {
            Some('*') if e.info().contains("unknown anchor") => anchor_len(s),
            Some('\r' | '\n') | None => 0,
            Some(c) => c.len_utf8(),
        };
        err("YAML_PARSE_ERROR", e.info(), self.span(f, d, a, b))
    }
}

fn anchor_len(s: &str) -> usize {
    let stop = |c: char| " \t\r\n\0\u{FEFF},[]{}".contains(c);
    s[1..].find(stop).map_or(s.len(), |n| n + 1)
}

type Map = BTreeMap<Node, Node>;
type Frame = (usize, usize, Kind);

enum Kind {
    Seq(Vec<Node>),
    Map(Map, Option<Node>),
}

fn push(st: &mut [Frame], root: &mut Option<Node>, value: CV, sp: Span) -> Result<(), Diagnostic> {
    let end = sp.byte_end;
    let n = Node {
        value,
        span: Some(sp),
    };
    let dup = |sps| Diagnostic::input_error("DUPLICATE_YAML_KEY", "duplicate key", sps);
    match st.last_mut() {
        None => *root = Some(n),
        Some((_, e, Kind::Seq(v))) => {
            *e = (*e).max(end);
            v.push(n);
        }
        Some((_, e, Kind::Map(m, key))) => {
            *e = (*e).max(end);
            if let Some(k) = key.take() {
                if let Some((p, _)) = m.get_key_value(&k) {
                    return Err(dup(p.span.iter().chain(k.span.iter()).cloned().collect()));
                }
                m.insert(k, n);
            } else {
                *key = Some(n);
            }
        }
    }
    Ok(())
}

/// Parses a multi-document YAML stream from `src`, retaining exact spans on every node
/// and preserving `doc_index` across empty documents.
pub fn parse_yaml_str(file: &str, src: &str) -> Result<Vec<LoadedDocument>, Diagnostic> {
    let idx = SrcIdx::new(src);
    // Use `new_from_iter(src.chars())` to avoid `StrInput`'s byte-length bug on reserved directives.
    let mut parser = Parser::new_from_iter(src.chars());
    let (mut docs, mut next_doc, mut active) = (Vec::new(), 0usize, None::<(usize, Span)>);
    let (mut stack, mut root) = (Vec::<Frame>::new(), None::<Node>);
    let (mut anchors, mut a_cnt, mut a_bytes) = (BTreeMap::<usize, Option<CV>>::new(), 0, 0usize);

    while let Some(item) = parser.next_event() {
        let d = active.as_ref().map_or(next_doc, |x| x.0);
        let (ev, raw_sp) = item.map_err(|e| idx.scan_err(file, d, &e))?;
        let (a, b) = (idx.at(raw_sp.start.index()), idx.at(raw_sp.end.index()));
        let (b, sp) = (b.max(a), |x, y| idx.span(file, d, x, y));
        match ev {
            Event::Nothing | Event::StreamStart | Event::StreamEnd => {}
            Event::DocumentStart(_) => {
                active = Some((next_doc, idx.span(file, next_doc, a, b)));
                (root, a_cnt, a_bytes) = (None, 0, 0);
                stack.clear();
                anchors.clear();
            }
            Event::DocumentEnd => {
                let Some((doc_index, sp0)) = active.take() else {
                    return Err(err("YAML_PARSE_ERROR", "unexpected document end", sp(a, b)));
                };
                let root = root.take();
                let span = root.as_ref().and_then(|n| n.span.clone()).unwrap_or(sp0);
                docs.push(LoadedDocument {
                    file: file.into(),
                    doc_index,
                    span,
                    root,
                });
                next_doc = doc_index + 1;
            }
            Event::SequenceStart(aid, ref tag) | Event::MappingStart(aid, ref tag) => {
                let seq = matches!(ev, Event::SequenceStart(..));
                let t = idx.src[idx.lines[idx.line(a) - 1]..a].trim_start_matches(' ');
                let in_map = matches!(stack.last(), Some((_, _, Kind::Map(..))));
                let dash = seq && in_map && tag.is_none() && aid == 0 && t.starts_with('-');
                let ok_dash = dash && t[1..].trim_matches([' ', '\t']).is_empty();
                let start = if ok_dash { a - t.len() } else { a };
                let s = sp(start, b.max(start));
                if stack.len() >= MAX_NESTING_DEPTH {
                    let msg = format!("YAML nesting depth exceeds limit of {MAX_NESTING_DEPTH}");
                    return Err(err("YAML_DEPTH_LIMIT", msg, s));
                }
                let exp = if seq { "seq" } else { "map" };
                let ok = |t: &Tag| matches!(core_tag(t), Some(k) if k == exp || k == "!");
                if let Some(t) = tag.as_deref().filter(|t| !ok(t)) {
                    return Err(err("INVALID_YAML_TAG", format!("bad tag `{t}`"), s));
                }
                if aid > 0 {
                    anchors.insert(aid, None);
                }
                if seq {
                    stack.push((start, start, Kind::Seq(vec![])));
                } else {
                    stack.push((start, start, Kind::Map(Map::new(), None)));
                }
            }
            Event::SequenceEnd | Event::MappingEnd => {
                let (st, end, val, cl) = match (matches!(ev, Event::SequenceEnd), stack.pop()) {
                    (true, Some((st, e, Kind::Seq(v)))) => (st, e, CV::Seq(v), b']'),
                    (false, Some((st, e, Kind::Map(m, None)))) => (st, e, CV::Map(m), b'}'),
                    _ => return Err(err("YAML_PARSE_ERROR", "bad container end", sp(a, b))),
                };
                let flow = src.as_bytes().get(a) == Some(&cl);
                let e = if flow { a + 1 } else { end.max(st) };
                push(&mut stack, &mut root, val, sp(st, e))?;
            }
            Event::Scalar(raw, st, aid, tag) => {
                let empty = stack.is_empty() && raw.is_empty() && st == ScalarStyle::Plain;
                if empty && aid == 0 && tag.is_none() {
                    continue;
                }
                let s = sp(a, scalar_end(&idx, st, a, b, &raw));
                let val = scalar_val(&raw, st, tag.as_deref(), &s)?;
                if aid > 0 {
                    anchors.insert(aid, Some(val.clone()));
                }
                push(&mut stack, &mut root, val, s)?;
            }
            Event::Alias(aid) => {
                let s = sp(a, b);
                let v = match anchors.get(&aid) {
                    None => return Err(err("YAML_UNRESOLVED_ALIAS", "unresolved alias", s)),
                    Some(None) => return Err(err("YAML_COLLECTION_ALIAS", "collection alias", s)),
                    Some(Some(v)) => v,
                };
                a_cnt += 1;
                if let CV::String(t) = v {
                    a_bytes = a_bytes.saturating_add(t.len());
                }
                if a_cnt > MAX_ALIAS_EXPANSIONS || a_bytes > MAX_ALIAS_BYTES {
                    return Err(err("YAML_ALIAS_LIMIT", "alias limit exceeded", s));
                }
                push(&mut stack, &mut root, v.clone(), s)?;
            }
        }
    }
    Ok(docs)
}

fn core_tag(t: &Tag) -> Option<&str> {
    match (t.handle.as_str(), t.suffix.as_str()) {
        ("tag:yaml.org,2002:", s) => Some(s),
        ("", "!") => Some("!"),
        ("", s) => s.strip_prefix("tag:yaml.org,2002:"),
        _ => None,
    }
}

fn scalar_val(raw: &str, st: ScalarStyle, tag: Option<&Tag>, sp: &Span) -> Result<CV, Diagnostic> {
    let e = |c, m| err(c, m, sp.clone());
    let bad = |t| e("INVALID_YAML_SCALAR", format!("invalid {t} `{raw}`"));
    let is_null = |s: &str| matches!(s, "" | "~" | "null" | "Null" | "NULL");
    let as_bool = |s: &str| match s {
        "true" | "True" | "TRUE" => Some(true),
        "false" | "False" | "FALSE" => Some(false),
        _ => None,
    };
    if let Some(t) = tag {
        let opt = |v: Option<CV>, k| v.ok_or_else(|| bad(k));
        return match core_tag(t) {
            Some("str" | "!") => Ok(CV::String(raw.into())),
            Some("null") => opt(is_null(raw).then_some(CV::Null), "!!null"),
            Some("bool") => opt(as_bool(raw).map(CV::Bool), "!!bool"),
            Some("int") => opt(parse_int(raw).and_then(Result::ok).map(CV::Int), "!!int"),
            Some("float") => opt(parse_float(raw).map(CV::Float), "!!float"),
            _ => Err(e("INVALID_YAML_TAG", format!("unsupported tag `{t}`"))),
        };
    }
    if st != ScalarStyle::Plain {
        return Ok(CV::String(raw.into()));
    }
    match (is_null(raw), as_bool(raw), parse_int(raw)) {
        (true, _, _) => Ok(CV::Null),
        (_, Some(v), _) => Ok(CV::Bool(v)),
        (_, _, Some(r)) => r.map(CV::Int).map_err(|()| bad("!!int")),
        _ => Ok(parse_float(raw).map_or_else(|| CV::String(raw.into()), CV::Float)),
    }
}

fn parse_int(s: &str) -> Option<Result<i128, ()>> {
    let (rad, d, raw) = match (s.strip_prefix("0o"), s.strip_prefix("0x")) {
        (Some(o), _) => (8, o, o),
        (_, Some(h)) => (16, h, h),
        _ => (10, s.strip_prefix(['+', '-']).unwrap_or(s), s),
    };
    let ok = !d.is_empty() && d.chars().all(|c| c.is_digit(rad));
    ok.then(|| i128::from_str_radix(raw, rad).map_err(|_| ()))
}

fn parse_float(s: &str) -> Option<CanonicalFloat> {
    let cf = CanonicalFloat::from_f64;
    match s {
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => return Some(cf(f64::INFINITY)),
        "-.inf" | "-.Inf" | "-.INF" => return Some(cf(f64::NEG_INFINITY)),
        ".nan" | ".NaN" | ".NAN" => return Some(cf(f64::NAN)),
        _ => {}
    }
    let r = s.strip_prefix(['+', '-']).unwrap_or(s);
    let (m, e) = r.split_once(['e', 'E']).unwrap_or((r, "0"));
    let e = e.strip_prefix(['+', '-']).unwrap_or(e);
    let dig = |x: &str| x.bytes().all(|b| b.is_ascii_digit());
    let m_ok = m.split_once('.').map_or(!m.is_empty() && dig(m), |(a, b)| {
        (!a.is_empty() || !b.is_empty()) && dig(a) && dig(b)
    });
    let ok = m_ok && !e.is_empty() && dig(e);
    ok.then(|| s.parse().ok().map(cf)).flatten()
}

fn scalar_end(idx: &SrcIdx<'_>, st: ScalarStyle, start: usize, end: usize, val: &str) -> usize {
    let (src, b, mut i) = (idx.src, idx.src.as_bytes(), start);
    while i < end {
        match b[i] {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'#' => i += src[i..end].find(['\r', '\n']).unwrap_or(end - i),
            b'!' if i + 1 < end && b[i + 1] == b'<' => {
                i += 2 + src[i + 2..end].find('>').map_or(end - i - 2, |n| n + 1);
            }
            b'&' | b'!' => i += anchor_len(&src[i..end]),
            _ => break,
        }
    }
    match (st, b.get(i)) {
        (ScalarStyle::SingleQuoted, Some(&b'\'')) | (ScalarStyle::DoubleQuoted, Some(&b'"')) => {
            let q = b[i];
            i += 1;
            while i < end {
                match b[i] {
                    b'\'' if q == b'\'' && i + 1 < end && b[i + 1] == b'\'' => i += 2,
                    b'\\' if q == b'"' => i = (i + 2).min(end),
                    c if c == q => return i + 1,
                    _ => i += 1,
                }
            }
            return end;
        }
        (ScalarStyle::Literal | ScalarStyle::Folded, Some(b'|' | b'>')) => {}
        _ => return end,
    }
    let is_h = |&&c: &&u8| b"+-123456789".contains(&c);
    let hdr = i + 1 + b[i + 1..end].iter().take_while(is_h).count();
    let keep = b[i + 1..hdr].contains(&b'+');
    let lead = val.bytes().take_while(|&c| c == b'\n').count();
    let sp = |s: &[u8]| s.iter().take_while(|&&c| c == b' ').count();
    let (has_t, first, mut ind, mut res) = (lead < val.len(), idx.line(hdr), 0, hdr);
    let count = idx.lines[first..idx.line(end)].partition_point(|&ls| ls < end);
    for li in first..first + count {
        let ls = idx.lines[li];
        let be = idx.lines.get(li + 1).copied().unwrap_or(b.len()).min(end);
        let ce = ls + idx.src[ls..be].trim_end_matches(['\r', '\n']).len();
        if has_t && li - first == lead {
            ind = sp(&b[ls..ce]).saturating_sub(sp(&val.as_bytes()[lead..]));
        }
        let eof = ce == be && end == b.len();
        let content = b[ls..ce].iter().any(|&c| c != b' ') || (ce - ls > ind && (ce != be || eof));
        let eof_k = eof && ((has_t && ce - ls >= ind.max(1)) || (!has_t && li == first && ce > ls));
        if (has_t && li - first >= lead && content) || (keep && eof_k) {
            res = ce;
        } else if keep && ce < be && !val.is_empty() {
            res = be;
        }
    }
    res
}

#[cfg(test)]
mod tests;
