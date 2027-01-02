//! Precomputed YAML line/byte offset index and block-scalar span refinement.

use saphyr_parser::{Marker, ScalarStyle, Span as YamlSpan};

use crate::model::Span;

/// O(N) precomputed character-index → UTF-8 byte-offset and 1-based line-start index.
///
/// Recognizes `\n`, `\r\n`, and standalone `\r` line breaks per YAML 1.2 §5.4.
#[derive(Debug, Clone)]
pub struct LineIndex<'a> {
    src: &'a str,
    char_bytes: Vec<usize>,
    line_starts: Vec<usize>,
}

impl<'a> LineIndex<'a> {
    /// Builds a line and character-offset index over `src` in O(N) time.
    pub fn new(src: &'a str) -> Self {
        let bytes = src.as_bytes();
        let (mut char_bytes, mut line_starts) = (Vec::new(), vec![0]);
        for (byte_idx, ch) in src.char_indices() {
            char_bytes.push(byte_idx);
            if ch == '\n' || (ch == '\r' && bytes.get(byte_idx + 1) != Some(&b'\n')) {
                line_starts.push(byte_idx + 1);
            }
        }
        char_bytes.push(src.len());
        Self {
            src,
            char_bytes,
            line_starts,
        }
    }

    pub fn src(&self) -> &'a str {
        self.src
    }
    pub fn char_len(&self) -> usize {
        self.char_bytes.len() - 1
    }
    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }
    pub fn try_char_to_byte(&self, char_idx: usize) -> Option<usize> {
        self.char_bytes.get(char_idx).copied()
    }
    pub fn char_to_byte(&self, char_idx: usize) -> usize {
        self.try_char_to_byte(char_idx).unwrap_or(self.src.len())
    }
    pub fn line_start_byte(&self, line: usize) -> Option<usize> {
        line.checked_sub(1)
            .and_then(|i| self.line_starts.get(i).copied())
    }
    pub fn line_of_byte(&self, byte_offset: usize) -> usize {
        let clamped = byte_offset.min(self.src.len());
        self.line_starts.partition_point(|&start| start <= clamped)
    }

    /// Constructs a provenance [`Span`] from an explicit UTF-8 byte range `start..end`.
    pub fn span_from_bytes(&self, file: &str, doc: usize, start: usize, end: usize) -> Span {
        let byte_start = start.min(self.src.len());
        let byte_end = end.min(self.src.len()).max(byte_start);
        let line = self.line_of_byte(byte_start);
        let end_line = if byte_end > byte_start {
            self.line_of_byte(byte_end - 1)
        } else {
            line
        };
        Span {
            file: file.into(),
            doc_index: doc,
            byte_start,
            byte_end,
            line,
            end_line,
        }
    }

    /// Converts a [`saphyr_parser::Span`] into a provenance [`Span`].
    pub fn span_from_yaml(&self, file: &str, doc: usize, raw: YamlSpan) -> Span {
        let start = self.char_to_byte(raw.start.index());
        let end = self.char_to_byte(raw.end.index()).max(start);
        self.span_from_bytes(file, doc, start, end)
    }

    /// Converts a point [`saphyr_parser::Marker`] into a zero-width provenance [`Span`].
    pub fn span_from_marker(&self, file: &str, doc: usize, marker: Marker) -> Span {
        let byte = self.char_to_byte(marker.index());
        self.span_from_bytes(file, doc, byte, byte)
    }

    /// Converts a scalar event span into a [`Span`], refining literal (`|`) and folded (`>`)
    /// block scalars so spans never drift onto trailing blank separators or following siblings.
    pub fn span_from_scalar(
        &self,
        file: &str,
        doc: usize,
        raw: YamlSpan,
        style: ScalarStyle,
        decoded: &str,
    ) -> Span {
        refine_block_scalar_span(self, file, doc, raw, style, decoded)
    }
}

/// Refines a literal (`|`) or folded (`>`) block-scalar span so `byte_end` and `end_line`
/// reflect the exact scalar extent (respecting chomping, explicit indentation, comments,
/// empty/whitespace-only bodies, and `\n` / `\r\n` / standalone `\r` endings).
pub fn refine_block_scalar_span(
    index: &LineIndex<'_>,
    file: &str,
    doc: usize,
    raw: YamlSpan,
    style: ScalarStyle,
    decoded: &str,
) -> Span {
    let indicator = match style {
        ScalarStyle::Literal => b'|',
        ScalarStyle::Folded => b'>',
        _ => return index.span_from_yaml(file, doc, raw),
    };
    let raw_start = index.char_to_byte(raw.start.index());
    let raw_end = index.char_to_byte(raw.end.index()).max(raw_start);
    let bytes = index.src().as_bytes();
    let Some(hdr) = find_block_header(bytes, raw_start, raw_end, indicator) else {
        return index.span_from_bytes(file, doc, raw_start, raw_end);
    };
    let (chomp, header_end, body_start) = parse_block_header(bytes, hdr, raw_end);
    let lines = split_raw_lines(bytes, body_start, raw_end);
    let trimmed = decoded.trim_end_matches('\n');
    let trailing_nls = decoded.len() - trimmed.len();
    let byte_end = if lines.is_empty() {
        header_end
    } else if trimmed.is_empty() {
        if chomp == b'+' && trailing_nls > 0 {
            lines[(trailing_nls - 1).min(lines.len() - 1)].1
        } else {
            header_end
        }
    } else {
        let count_nl = |s: &[u8]| s.iter().filter(|&&b| b == b'\n').count();
        let last = match lines.iter().rposition(|l| l.2) {
            Some(p) => {
                let extra = trimmed
                    .bytes()
                    .rposition(|b| b != b' ' && b != b'\n')
                    .map_or(0, |k| count_nl(&trimmed.as_bytes()[k + 1..]));
                (p + extra).min(lines.len() - 1)
            }
            None => count_nl(trimmed.as_bytes()).min(lines.len() - 1),
        };
        match chomp {
            b'-' => lines[last].0,
            b'+' => lines[(last + trailing_nls.saturating_sub(1)).min(lines.len() - 1)].1,
            _ => lines[last].1,
        }
    };
    index.span_from_bytes(file, doc, raw_start, byte_end)
}

fn find_block_header(bytes: &[u8], mut i: usize, end: usize, indicator: u8) -> Option<usize> {
    let scan = |i: &mut usize, pred: fn(u8) -> bool| {
        while *i < end && pred(bytes[*i]) {
            *i += 1;
        }
    };
    while i < end {
        match bytes[i] {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'#' => scan(&mut i, |b| !matches!(b, b'\r' | b'\n')),
            b'!' if i + 1 < end && bytes[i + 1] == b'<' => {
                i += 2;
                scan(&mut i, |b| b != b'>');
                i = (i + 1).min(end);
            }
            b'!' | b'&' => {
                i += 1;
                scan(&mut i, |b| !b" \t\r\n,[]{}".contains(&b));
            }
            b if b == indicator => return Some(i),
            _ => return None,
        }
    }
    None
}

fn parse_block_header(bytes: &[u8], hdr: usize, end: usize) -> (u8, usize, usize) {
    let (mut i, mut chomp, mut indent) = (hdr + 1, 0u8, false);
    while i < end {
        match bytes[i] {
            b @ (b'-' | b'+') if chomp == 0 => chomp = b,
            b'1'..=b'9' if !indent => indent = true,
            _ => break,
        }
        i += 1;
    }
    let header_end = i;
    while i < end && !matches!(bytes[i], b'\r' | b'\n') {
        i += 1;
    }
    (chomp, header_end, i + line_break_len(bytes, i, end))
}

fn split_raw_lines(bytes: &[u8], mut pos: usize, end: usize) -> Vec<(usize, usize, bool)> {
    let mut lines = Vec::new();
    while pos < end {
        let (mut cur, mut has_non_space) = (pos, false);
        while cur < end && !matches!(bytes[cur], b'\r' | b'\n') {
            has_non_space |= bytes[cur] != b' ';
            cur += 1;
        }
        let break_end = cur + line_break_len(bytes, cur, end);
        lines.push((cur, break_end, has_non_space));
        pos = break_end;
    }
    lines
}

fn line_break_len(bytes: &[u8], idx: usize, end: usize) -> usize {
    match bytes.get(idx).filter(|_| idx < end) {
        Some(b'\r') if idx + 1 < end && bytes[idx + 1] == b'\n' => 2,
        Some(b'\r' | b'\n') => 1,
        _ => 0,
    }
}
