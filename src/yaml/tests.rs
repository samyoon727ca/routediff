use saphyr_parser::{Event, Marker, Parser, ScalarStyle, Span as YamlSpan, Tag};

use super::*;
use crate::model::{CanonicalFloat, CanonicalValue, ExitCode, Span};

struct ParsedScalar {
    value: String,
    style: ScalarStyle,
    tag: Option<Tag>,
    raw_span: YamlSpan,
    span: Span,
}

fn parse_scalars(yaml: &str) -> (LineIndex<'_>, Vec<ParsedScalar>) {
    let index = LineIndex::new(yaml);
    let mut out = Vec::new();
    let mut doc_index = 0usize;
    let mut seen_doc = false;
    for item in Parser::new_from_iter(yaml.chars()) {
        let (ev, raw_span) = item.expect("valid YAML test fixture");
        match ev {
            Event::DocumentStart(_) => {
                if seen_doc {
                    doc_index += 1;
                }
                seen_doc = true;
            }
            Event::Scalar(val, style, _, tag) => {
                let value = val.into_owned();
                let span = index.span_from_scalar("test.yaml", doc_index, raw_span, style, &value);
                out.push(ParsedScalar {
                    value,
                    style,
                    tag: tag.map(|t| t.into_owned()),
                    raw_span,
                    span,
                });
            }
            _ => {}
        }
    }
    (index, out)
}

fn find_mapping_value<'a>(scalars: &'a [ParsedScalar], key: &str) -> &'a ParsedScalar {
    scalars
        .windows(2)
        .find(|w| w[0].value == key)
        .map(|w| &w[1])
        .unwrap_or_else(|| panic!("mapping key `{key}` not found"))
}

fn dummy_span(line: usize) -> Span {
    Span {
        file: "input.yaml".into(),
        doc_index: 0,
        byte_start: 10,
        byte_end: 20,
        line,
        end_line: line,
    }
}

#[test]
fn line_index_empty_and_eof_boundaries() {
    let empty = LineIndex::new("");
    assert_eq!(empty.src(), "");
    assert_eq!(empty.char_len(), 0);
    assert_eq!(empty.line_count(), 1);
    assert_eq!(empty.try_char_to_byte(0), Some(0));
    assert_eq!(empty.try_char_to_byte(1), None);
    assert_eq!(empty.char_to_byte(0), 0);
    assert_eq!(empty.char_to_byte(99), 0);
    assert_eq!(empty.line_start_byte(0), None);
    assert_eq!(empty.line_start_byte(1), Some(0));
    assert_eq!(empty.line_start_byte(2), None);
    assert_eq!(empty.line_of_byte(0), 1);
    assert_eq!(empty.line_of_byte(5), 1);
    assert_eq!(
        empty.span_from_bytes("e.yaml", 0, 0, 0),
        Span {
            file: "e.yaml".into(),
            doc_index: 0,
            byte_start: 0,
            byte_end: 0,
            line: 1,
            end_line: 1,
        }
    );

    // File without trailing newline: EOF stays on line 1.
    let no_nl = LineIndex::new("a: 1");
    assert_eq!(no_nl.line_count(), 1);
    assert_eq!(no_nl.line_of_byte(4), 1);
    let eof_no_nl = no_nl.span_from_marker("f.yaml", 0, Marker::new(4, 1, 4));
    assert_eq!((eof_no_nl.byte_start, eof_no_nl.byte_end), (4, 4));
    assert_eq!((eof_no_nl.line, eof_no_nl.end_line), (1, 1));

    // File with trailing LF / CRLF / standalone CR: full line stays on line 1, EOF marker is line 2.
    for (src, len) in [("a: 1\n", 5), ("a: 1\r\n", 6), ("a: 1\r", 5)] {
        let idx = LineIndex::new(src);
        assert_eq!(idx.line_count(), 2, "src={src:?}");
        assert_eq!(idx.line_start_byte(2), Some(len), "src={src:?}");
        let full = idx.span_from_bytes("f.yaml", 0, 0, len);
        assert_eq!((full.line, full.end_line), (1, 1), "src={src:?}");
        let eof = idx.span_from_marker("f.yaml", 0, Marker::new(idx.char_len(), 2, 0));
        assert_eq!((eof.byte_start, eof.byte_end), (len, len), "src={src:?}");
        assert_eq!((eof.line, eof.end_line), (2, 2), "src={src:?}");
    }

    // Defensive clamping for inverted/out-of-range byte or char spans.
    let clamped = no_nl.span_from_bytes("f.yaml", 2, 100, 1);
    assert_eq!(clamped.byte_start, 4);
    assert_eq!(clamped.byte_end, 4);
    assert_eq!(clamped.doc_index, 2);
    let inverted = no_nl.span_from_yaml(
        "f.yaml",
        0,
        YamlSpan::new(Marker::new(3, 1, 3), Marker::new(1, 1, 1)),
    );
    assert_eq!((inverted.byte_start, inverted.byte_end), (3, 3));
}

#[test]
fn line_index_mixed_line_endings_standalone_cr_and_multibyte_utf8() {
    // 2-byte 'é', standalone CR, 3-byte '€', CRLF, 4-byte '😀', LF, CR, CRLF, LF
    let src = "é\r€\r\n😀\n\r\r\n\n";
    let idx = LineIndex::new(src);
    assert_eq!(idx.char_len(), 11);
    assert_eq!(idx.line_count(), 7);
    assert_eq!(idx.line_start_byte(1), Some(0)); // "é\r"
    assert_eq!(idx.line_start_byte(2), Some(3)); // "€\r\n"
    assert_eq!(idx.line_start_byte(3), Some(8)); // "😀\n"
    assert_eq!(idx.line_start_byte(4), Some(13)); // "\r"
    assert_eq!(idx.line_start_byte(5), Some(14)); // "\r\n"
    assert_eq!(idx.line_start_byte(6), Some(16)); // "\n"
    assert_eq!(idx.line_start_byte(7), Some(17)); // EOF

    let expected_char_bytes = [0, 2, 3, 6, 7, 8, 12, 13, 14, 15, 16, 17];
    for (ci, &expected) in expected_char_bytes.iter().enumerate() {
        assert_eq!(idx.try_char_to_byte(ci), Some(expected), "char_idx={ci}");
        assert_eq!(idx.char_to_byte(ci), expected, "char_idx={ci}");
    }
    assert_eq!(idx.try_char_to_byte(12), None);

    // Interior UTF-8 bytes map to the exact same line as their leading byte.
    assert_eq!(idx.line_of_byte(0), 1);
    assert_eq!(idx.line_of_byte(1), 1);
    assert_eq!(idx.line_of_byte(2), 1); // standalone '\r' belongs to line 1
    assert_eq!(idx.line_of_byte(3), 2);
    assert_eq!(idx.line_of_byte(5), 2);
    assert_eq!(idx.line_of_byte(6), 2); // '\r' of CRLF belongs to line 2
    assert_eq!(idx.line_of_byte(7), 2); // '\n' of CRLF belongs to line 2
    assert_eq!(idx.line_of_byte(8), 3);
    assert_eq!(idx.line_of_byte(11), 3); // 4th byte of '😀'
    assert_eq!(idx.line_of_byte(12), 3); // '\n'
    assert_eq!(idx.line_of_byte(13), 4);
    assert_eq!(idx.line_of_byte(14), 5);
    assert_eq!(idx.line_of_byte(15), 5);
    assert_eq!(idx.line_of_byte(16), 6);
    assert_eq!(idx.line_of_byte(17), 7);

    // End-to-end parsing with standalone CR, CRLF, LF, and multi-byte UTF-8 keys/values.
    let yaml = "# café → route\rfirst: αβγ\r\nsecond: \"hi\r  😀\"\nthird: ok";
    let (idx, scalars) = parse_scalars(yaml);
    let first = find_mapping_value(&scalars, "first");
    assert_eq!((first.span.line, first.span.end_line), (2, 2));
    assert_eq!(&yaml[first.span.byte_start..first.span.byte_end], "αβγ");

    let second = find_mapping_value(&scalars, "second");
    assert_eq!((second.span.line, second.span.end_line), (3, 4));
    assert_eq!(
        &yaml[second.span.byte_start..second.span.byte_end],
        "\"hi\r  😀\""
    );

    let third = find_mapping_value(&scalars, "third");
    assert_eq!((third.span.line, third.span.end_line), (5, 5));
    assert_eq!(&yaml[third.span.byte_start..third.span.byte_end], "ok");
    assert_eq!(
        idx.span_from_yaml("test.yaml", 0, third.raw_span),
        third.span
    );

    // Non-ASCII reserved directive and multi-document doc_index with leading BOM.
    let multi = "\u{FEFF}%CAFÉ café → route\r---\rkey: val1\r\n---\nkey: val2\n";
    let (_, msc) = parse_scalars(multi);
    assert_eq!(msc.len(), 4);
    assert_eq!(msc[1].span.doc_index, 0);
    assert_eq!((msc[1].span.line, msc[1].span.end_line), (3, 3));
    assert_eq!(&multi[msc[1].span.byte_start..msc[1].span.byte_end], "val1");
    assert_eq!(msc[3].span.doc_index, 1);
    assert_eq!((msc[3].span.line, msc[3].span.end_line), (5, 5));
    assert_eq!(&multi[msc[3].span.byte_start..msc[3].span.byte_end], "val2");
}

#[test]
fn block_scalar_literal_and_folded_chomping_and_trailing_separators() {
    let yaml = "\
root:
  clip_lit: |
    alpha
    beta

  strip_lit: |-
    alpha
    beta

  keep_lit: |+
    alpha
    beta

  clip_fold: >
    one
    two

  strip_fold: >-
    one
    two

  keep_fold: >+
    one
    two


  tail: done
";
    let (_, scalars) = parse_scalars(yaml);

    let clip_lit = find_mapping_value(&scalars, "clip_lit");
    assert_eq!(clip_lit.value, "alpha\nbeta\n");
    assert_eq!((clip_lit.span.line, clip_lit.span.end_line), (2, 4));
    assert_eq!(
        &yaml[clip_lit.span.byte_start..clip_lit.span.byte_end],
        "|\n    alpha\n    beta\n"
    );

    let strip_lit = find_mapping_value(&scalars, "strip_lit");
    assert_eq!(strip_lit.value, "alpha\nbeta");
    assert_eq!((strip_lit.span.line, strip_lit.span.end_line), (6, 8));
    assert_eq!(
        &yaml[strip_lit.span.byte_start..strip_lit.span.byte_end],
        "|-\n    alpha\n    beta"
    );

    let keep_lit = find_mapping_value(&scalars, "keep_lit");
    assert_eq!(keep_lit.value, "alpha\nbeta\n\n");
    assert_eq!((keep_lit.span.line, keep_lit.span.end_line), (10, 13));
    assert_eq!(
        &yaml[keep_lit.span.byte_start..keep_lit.span.byte_end],
        "|+\n    alpha\n    beta\n\n"
    );

    let clip_fold = find_mapping_value(&scalars, "clip_fold");
    assert_eq!(clip_fold.value, "one two\n");
    assert_eq!((clip_fold.span.line, clip_fold.span.end_line), (14, 16));
    assert_eq!(
        &yaml[clip_fold.span.byte_start..clip_fold.span.byte_end],
        ">\n    one\n    two\n"
    );

    let strip_fold = find_mapping_value(&scalars, "strip_fold");
    assert_eq!(strip_fold.value, "one two");
    assert_eq!((strip_fold.span.line, strip_fold.span.end_line), (18, 20));
    assert_eq!(
        &yaml[strip_fold.span.byte_start..strip_fold.span.byte_end],
        ">-\n    one\n    two"
    );

    let keep_fold = find_mapping_value(&scalars, "keep_fold");
    assert_eq!(keep_fold.value, "one two\n\n\n");
    assert_eq!((keep_fold.span.line, keep_fold.span.end_line), (22, 26));
    assert_eq!(
        &yaml[keep_fold.span.byte_start..keep_fold.span.byte_end],
        ">+\n    one\n    two\n\n\n"
    );

    let tail = find_mapping_value(&scalars, "tail");
    assert_eq!((tail.span.line, tail.span.end_line), (27, 27));
    assert_eq!(&yaml[tail.span.byte_start..tail.span.byte_end], "done");
}

#[test]
fn block_scalar_explicit_indent_header_comments_and_order_variants() {
    let yaml = "\
a: |2- # header comment with | > + - café
    indented

b: |-2   # reverse order
    indented
c: |+1 # keep with indent 1
   body

d: >2+ # folded keep
    line1
    line2

e: >9- # max indent indicator 9
           deep
f: end
";
    let (_, scalars) = parse_scalars(yaml);

    let a = find_mapping_value(&scalars, "a");
    assert_eq!(a.value, "  indented");
    assert_eq!((a.span.line, a.span.end_line), (1, 2));
    assert_eq!(
        &yaml[a.span.byte_start..a.span.byte_end],
        "|2- # header comment with | > + - café\n    indented"
    );

    let b = find_mapping_value(&scalars, "b");
    assert_eq!(b.value, "  indented");
    assert_eq!((b.span.line, b.span.end_line), (4, 5));
    assert_eq!(
        &yaml[b.span.byte_start..b.span.byte_end],
        "|-2   # reverse order\n    indented"
    );

    let c = find_mapping_value(&scalars, "c");
    assert_eq!(c.value, "  body\n\n");
    assert_eq!((c.span.line, c.span.end_line), (6, 8));
    assert_eq!(
        &yaml[c.span.byte_start..c.span.byte_end],
        "|+1 # keep with indent 1\n   body\n\n"
    );

    let d = find_mapping_value(&scalars, "d");
    assert_eq!(d.value, "  line1\n  line2\n\n");
    assert_eq!((d.span.line, d.span.end_line), (9, 12));
    assert_eq!(
        &yaml[d.span.byte_start..d.span.byte_end],
        ">2+ # folded keep\n    line1\n    line2\n\n"
    );

    let e = find_mapping_value(&scalars, "e");
    assert_eq!(e.value, "  deep");
    assert_eq!((e.span.line, e.span.end_line), (13, 14));
    assert_eq!(
        &yaml[e.span.byte_start..e.span.byte_end],
        ">9- # max indent indicator 9\n           deep"
    );
}

#[test]
fn block_scalar_empty_and_whitespace_only_bodies() {
    // Empty bodies across clip, strip, keep, comments, and blank separators.
    let yaml = "\
empty_clip: |
empty_strip: |- # comment

empty_keep_none: |+
empty_keep_blanks: |+


after: ok
";
    let (_, scalars) = parse_scalars(yaml);

    let empty_clip = find_mapping_value(&scalars, "empty_clip");
    assert_eq!(empty_clip.value, "");
    assert_eq!((empty_clip.span.line, empty_clip.span.end_line), (1, 1));
    assert_eq!(
        &yaml[empty_clip.span.byte_start..empty_clip.span.byte_end],
        "|"
    );

    let empty_strip = find_mapping_value(&scalars, "empty_strip");
    assert_eq!(empty_strip.value, "");
    assert_eq!((empty_strip.span.line, empty_strip.span.end_line), (2, 2));
    assert_eq!(
        &yaml[empty_strip.span.byte_start..empty_strip.span.byte_end],
        "|-"
    );

    let empty_keep_none = find_mapping_value(&scalars, "empty_keep_none");
    assert_eq!(empty_keep_none.value, "");
    assert_eq!(
        (empty_keep_none.span.line, empty_keep_none.span.end_line),
        (4, 4)
    );
    assert_eq!(
        &yaml[empty_keep_none.span.byte_start..empty_keep_none.span.byte_end],
        "|+"
    );

    let empty_keep_blanks = find_mapping_value(&scalars, "empty_keep_blanks");
    assert_eq!(empty_keep_blanks.value, "\n\n");
    assert_eq!(
        (empty_keep_blanks.span.line, empty_keep_blanks.span.end_line),
        (5, 7)
    );
    assert_eq!(
        &yaml[empty_keep_blanks.span.byte_start..empty_keep_blanks.span.byte_end],
        "|+\n\n\n"
    );

    // Explicit indent with whitespace-only content lines (> indent) vs blank lines (<= indent).
    let ws = concat!(
        "root:\n",
        "  ws_content_strip: |-2\n",
        "     \n", // 5 spaces > indent 4 => 1 content space
        "    \n",  // 4 spaces <= indent 4 => trailing blank
        "  ws_content_clip: |2\n",
        "\n",       // leading blank
        "     \n",  // 5 spaces => content " "
        "      \n", // 6 spaces => content "  "
        "    \n",   // trailing blank
        "  ws_blank_only: |2\n",
        "    \n", // 4 spaces <= indent 4 => empty body
        "  after_text_lit: |-2\n",
        "    hello\n",
        "    \n",  // internal blank
        "     \n", // space-only content line
        "    \n",  // trailing blank
        "  after_text_fold: >-2\n",
        "    hello\n",
        "     \n", // space-only content line
        "    \n",  // trailing blank
        "  tab_content: |-\n",
        "    hello\n",
        "    \t\n", // tab is content, not indentation
        "  done: 1\n",
    );
    let (_, ws_scalars) = parse_scalars(ws);

    let ws_strip = find_mapping_value(&ws_scalars, "ws_content_strip");
    assert_eq!(ws_strip.value, " ");
    assert_eq!((ws_strip.span.line, ws_strip.span.end_line), (2, 3));
    assert_eq!(
        &ws[ws_strip.span.byte_start..ws_strip.span.byte_end],
        "|-2\n     "
    );

    let ws_clip = find_mapping_value(&ws_scalars, "ws_content_clip");
    assert_eq!(ws_clip.value, "\n \n  \n");
    assert_eq!((ws_clip.span.line, ws_clip.span.end_line), (5, 8));
    assert_eq!(
        &ws[ws_clip.span.byte_start..ws_clip.span.byte_end],
        "|2\n\n     \n      \n"
    );

    let ws_blank = find_mapping_value(&ws_scalars, "ws_blank_only");
    assert_eq!(ws_blank.value, "");
    assert_eq!((ws_blank.span.line, ws_blank.span.end_line), (10, 10));
    assert_eq!(&ws[ws_blank.span.byte_start..ws_blank.span.byte_end], "|2");

    let after_lit = find_mapping_value(&ws_scalars, "after_text_lit");
    assert_eq!(after_lit.value, "hello\n\n ");
    assert_eq!((after_lit.span.line, after_lit.span.end_line), (12, 15));
    assert_eq!(
        &ws[after_lit.span.byte_start..after_lit.span.byte_end],
        "|-2\n    hello\n    \n     "
    );

    let after_fold = find_mapping_value(&ws_scalars, "after_text_fold");
    assert_eq!(after_fold.value, "hello\n ");
    assert_eq!((after_fold.span.line, after_fold.span.end_line), (17, 19));
    assert_eq!(
        &ws[after_fold.span.byte_start..after_fold.span.byte_end],
        ">-2\n    hello\n     "
    );

    let tab_content = find_mapping_value(&ws_scalars, "tab_content");
    assert_eq!(tab_content.value, "hello\n\t");
    assert_eq!((tab_content.span.line, tab_content.span.end_line), (21, 23));
    assert_eq!(
        &ws[tab_content.span.byte_start..tab_content.span.byte_end],
        "|-\n    hello\n    \t"
    );

    // EOF edge cases: bare header, unterminated content, unterminated space-only lines.
    for (src, expected_val, expected_slice, expected_lines) in [
        ("a: |", "", "|", (1, 1)),
        ("a: |+\n  ", "\n", "|+\n  ", (1, 2)),
        ("a: |+\n  \n  ", "\n", "|+\n  \n", (1, 2)),
        ("a: |+\n  hi\n  ", "hi\n\n", "|+\n  hi\n  ", (1, 3)),
        ("a: |+\n  hi\n ", "hi\n", "|+\n  hi\n", (1, 2)),
        ("a: |\n  hi", "hi\n", "|\n  hi", (1, 2)),
        ("a: |-\n  hi", "hi", "|-\n  hi", (1, 2)),
        ("a: |2\n  hi\n   ", "hi\n \n", "|2\n  hi\n   ", (1, 3)),
    ] {
        let (_, sc) = parse_scalars(src);
        let a = find_mapping_value(&sc, "a");
        assert_eq!(a.value, expected_val, "src={src:?}");
        assert_eq!(
            (a.span.line, a.span.end_line),
            expected_lines,
            "src={src:?}"
        );
        assert_eq!(
            &src[a.span.byte_start..a.span.byte_end],
            expected_slice,
            "src={src:?}"
        );
    }
}

#[test]
fn block_scalar_standalone_cr_crlf_and_nested_sequences_and_tags() {
    // Standalone CR and CRLF line endings across clip, strip, and keep.
    for eol in ["\n", "\r\n", "\r"] {
        let yaml = format!(
            "a: |{eol}  hello{eol}{eol}b: |-{eol}  world{eol}c: |+{eol}  keep{eol}{eol}d: 1{eol}"
        );
        let (_, scalars) = parse_scalars(&yaml);

        let a = find_mapping_value(&scalars, "a");
        assert_eq!((a.span.line, a.span.end_line), (1, 2), "eol={eol:?}");
        assert_eq!(
            &yaml[a.span.byte_start..a.span.byte_end],
            format!("|{eol}  hello{eol}"),
            "eol={eol:?}"
        );

        let b = find_mapping_value(&scalars, "b");
        assert_eq!((b.span.line, b.span.end_line), (4, 5), "eol={eol:?}");
        assert_eq!(
            &yaml[b.span.byte_start..b.span.byte_end],
            format!("|-{eol}  world"),
            "eol={eol:?}"
        );

        let c = find_mapping_value(&scalars, "c");
        assert_eq!((c.span.line, c.span.end_line), (6, 8), "eol={eol:?}");
        assert_eq!(
            &yaml[c.span.byte_start..c.span.byte_end],
            format!("|+{eol}  keep{eol}{eol}"),
            "eol={eol:?}"
        );

        let d = find_mapping_value(&scalars, "d");
        assert_eq!((d.span.line, d.span.end_line), (9, 9), "eol={eol:?}");
    }

    // Mixed CR / CRLF / LF endings within a single block scalar.
    let mixed = "a: |\r  line1\r\n  line2\n\rb: 1\n";
    let (_, msc) = parse_scalars(mixed);
    let ma = find_mapping_value(&msc, "a");
    assert_eq!(ma.value, "line1\nline2\n");
    assert_eq!((ma.span.line, ma.span.end_line), (1, 3));
    assert_eq!(
        &mixed[ma.span.byte_start..ma.span.byte_end],
        "|\r  line1\r\n  line2\n"
    );

    // Nested sequences, mappings inside sequences, explicit mapping key, comments, and tags/anchors.
    let nested = "\
items:
  - |
    seq-one

  - >-
    seq-two
  - inner: |+2
        nested

    # intermediate comment
    sibling: ok
tagged: !<tag:yaml.org,2002:str> >
  folded-verbatim
anchored: &a|b !!str # comment | >
  |
    after-props
next: 1
";
    let (_, sc) = parse_scalars(nested);

    let seq_one = sc.iter().find(|s| s.value == "seq-one\n").unwrap();
    assert_eq!((seq_one.span.line, seq_one.span.end_line), (2, 3));
    assert_eq!(
        &nested[seq_one.span.byte_start..seq_one.span.byte_end],
        "|\n    seq-one\n"
    );

    let seq_two = sc.iter().find(|s| s.value == "seq-two").unwrap();
    assert_eq!((seq_two.span.line, seq_two.span.end_line), (5, 6));
    assert_eq!(
        &nested[seq_two.span.byte_start..seq_two.span.byte_end],
        ">-\n    seq-two"
    );

    let inner = find_mapping_value(&sc, "inner");
    assert_eq!(inner.value, "  nested\n\n");
    assert_eq!((inner.span.line, inner.span.end_line), (7, 9));
    assert_eq!(
        &nested[inner.span.byte_start..inner.span.byte_end],
        "|+2\n        nested\n\n"
    );

    let tagged = find_mapping_value(&sc, "tagged");
    assert_eq!(tagged.value, "folded-verbatim\n");
    assert_eq!((tagged.span.line, tagged.span.end_line), (12, 13));
    assert_eq!(
        &nested[tagged.span.byte_start..tagged.span.byte_end],
        "!<tag:yaml.org,2002:str> >\n  folded-verbatim\n"
    );

    let anchored = find_mapping_value(&sc, "anchored");
    assert_eq!(anchored.value, "after-props\n");
    assert_eq!((anchored.span.line, anchored.span.end_line), (14, 16));
    assert_eq!(
        &nested[anchored.span.byte_start..anchored.span.byte_end],
        "&a|b !!str # comment | >\n  |\n    after-props\n"
    );

    // Root-level block scalar terminated by `...` and explicit block-scalar mapping key.
    let root_doc = "|\nhello\n...\n";
    let (_, root_sc) = parse_scalars(root_doc);
    assert_eq!(root_sc.len(), 1);
    assert_eq!((root_sc[0].span.line, root_sc[0].span.end_line), (1, 2));
    assert_eq!(
        &root_doc[root_sc[0].span.byte_start..root_sc[0].span.byte_end],
        "|\nhello\n"
    );

    let explicit_key = "? |\n  my-key\n\n: my-val\n";
    let (_, ek_sc) = parse_scalars(explicit_key);
    assert_eq!((ek_sc[0].span.line, ek_sc[0].span.end_line), (1, 2));
    assert_eq!(
        &explicit_key[ek_sc[0].span.byte_start..ek_sc[0].span.byte_end],
        "|\n  my-key\n"
    );

    // Synthetic non-matching span falls back cleanly without panicking.
    let idx = LineIndex::new("plain");
    let fallback = refine_block_scalar_span(
        &idx,
        "syn.yaml",
        0,
        YamlSpan::new(Marker::new(0, 1, 0), Marker::new(5, 1, 5)),
        ScalarStyle::Literal,
        "plain",
    );
    assert_eq!((fallback.byte_start, fallback.byte_end), (0, 5));
    assert_eq!((fallback.line, fallback.end_line), (1, 1));
}

#[test]
fn core_schema_plain_null_bool_and_non_plain_styles() {
    let sp = dummy_span(3);

    for raw in ["", "~", "null", "Null", "NULL"] {
        assert_eq!(
            resolve_scalar(raw, ScalarStyle::Plain, None, &sp).unwrap(),
            CanonicalValue::Null,
            "raw={raw:?}"
        );
    }
    for raw in ["nUll", "nil", "None", "NULL "] {
        assert_eq!(
            resolve_scalar(raw, ScalarStyle::Plain, None, &sp).unwrap(),
            CanonicalValue::String(raw.into()),
            "raw={raw:?}"
        );
    }

    for raw in ["true", "True", "TRUE"] {
        assert_eq!(
            resolve_scalar(raw, ScalarStyle::Plain, None, &sp).unwrap(),
            CanonicalValue::Bool(true)
        );
    }
    for raw in ["false", "False", "FALSE"] {
        assert_eq!(
            resolve_scalar(raw, ScalarStyle::Plain, None, &sp).unwrap(),
            CanonicalValue::Bool(false)
        );
    }
    // YAML 1.1 booleans are plain strings in YAML 1.2 Core Schema.
    for raw in [
        "yes", "Yes", "YES", "no", "No", "NO", "on", "On", "ON", "off", "Off", "OFF", "y", "n",
        "tRuE",
    ] {
        assert_eq!(
            resolve_scalar(raw, ScalarStyle::Plain, None, &sp).unwrap(),
            CanonicalValue::String(raw.into()),
            "raw={raw:?}"
        );
    }

    // Untagged quoted and block scalars always resolve to String.
    for style in [
        ScalarStyle::SingleQuoted,
        ScalarStyle::DoubleQuoted,
        ScalarStyle::Literal,
        ScalarStyle::Folded,
    ] {
        for raw in ["", "null", "true", "42", "3.14", ".inf", ".nan"] {
            assert_eq!(
                resolve_scalar(raw, style, None, &sp).unwrap(),
                CanonicalValue::String(raw.into()),
                "style={style:?}, raw={raw:?}"
            );
        }
    }
}

#[test]
fn core_schema_integers_boundaries_and_overflow() {
    let sp = dummy_span(7);
    let max_dec = i128::MAX.to_string();
    let min_dec = i128::MIN.to_string();
    let plus_max = format!("+{max_dec}");
    let max_oct = format!("0o{:o}", i128::MAX);
    let max_hex = format!("0x{:x}", i128::MAX);

    for (raw, expected) in [
        ("0", 0),
        ("+0", 0),
        ("-0", 0),
        ("42", 42),
        ("+42", 42),
        ("-42", -42),
        ("010", 10), // YAML 1.2 leading-zero is decimal, not octal
        ("007", 7),
        ("08", 8),
        ("-08", -8),
        ("00000000000000000000000000000000000000000001", 1),
        ("-0000000000000000000000000000000000000000000", 0),
        ("0o0", 0),
        ("0o000000000000000000000000000000000000000007", 7),
        ("0o7", 7),
        ("0o10", 8),
        ("0o755", 0o755),
        ("0x0", 0),
        ("0x000000000000000000000000000000000000000001", 1),
        ("0x10", 16),
        ("0xdeadBEEF", 0xdead_beef),
        (max_dec.as_str(), i128::MAX),
        (plus_max.as_str(), i128::MAX),
        (min_dec.as_str(), i128::MIN),
        (max_oct.as_str(), i128::MAX),
        (max_hex.as_str(), i128::MAX),
    ] {
        assert_eq!(
            resolve_scalar(raw, ScalarStyle::Plain, None, &sp).unwrap(),
            CanonicalValue::Int(expected),
            "raw={raw:?}"
        );
    }

    // Non-Core-Schema integer-like forms fall back to String when untagged plain.
    for raw in [
        "1_000", "0b101", "+0x10", "-0x10", "0X10", "+0o10", "-0o10", "0O10", "0o8", "0x", "0o",
        "0x+1", "0o+1", "12:30", "+", "-", "++1", "--1",
    ] {
        assert_eq!(
            resolve_scalar(raw, ScalarStyle::Plain, None, &sp).unwrap(),
            CanonicalValue::String(raw.into()),
            "raw={raw:?}"
        );
    }

    // Integer overflow fails closed with exit-64 and exact span (never silently string or panic).
    let oct_overflow = format!("0o{:o}", (i128::MAX as u128) + 1);
    assert_eq!(
        oct_overflow,
        "0o2000000000000000000000000000000000000000000"
    );
    let huge = "9".repeat(120);
    for overflow in [
        "170141183460469231731687303715884105728",  // i128::MAX + 1
        "-170141183460469231731687303715884105729", // i128::MIN - 1
        "0x80000000000000000000000000000000",       // i128::MAX + 1 hex
        oct_overflow.as_str(),                      // i128::MAX + 1 octal
        huge.as_str(),
    ] {
        let diag = resolve_scalar(overflow, ScalarStyle::Plain, None, &sp)
            .expect_err(&format!("expected overflow for `{overflow}`"));
        assert_eq!(diag.exit_code, ExitCode::InputOrUsage);
        assert_eq!(diag.code, "YAML_INT_OVERFLOW");
        assert_eq!(diag.spans, vec![sp.clone()]);
    }
}

#[test]
fn core_schema_lossless_floats_nan_inf_signed_zero_and_precision() {
    let sp = dummy_span(9);

    for raw in [".inf", ".Inf", ".INF", "+.inf", "+.Inf", "+.INF"] {
        assert_eq!(
            resolve_scalar(raw, ScalarStyle::Plain, None, &sp).unwrap(),
            CanonicalValue::Float(CanonicalFloat::from_f64(f64::INFINITY)),
            "raw={raw:?}"
        );
    }
    for raw in ["-.inf", "-.Inf", "-.INF"] {
        assert_eq!(
            resolve_scalar(raw, ScalarStyle::Plain, None, &sp).unwrap(),
            CanonicalValue::Float(CanonicalFloat::from_f64(f64::NEG_INFINITY)),
            "raw={raw:?}"
        );
    }
    for raw in [".nan", ".NaN", ".NAN"] {
        let CanonicalValue::Float(cf) = resolve_scalar(raw, ScalarStyle::Plain, None, &sp).unwrap()
        else {
            panic!("expected Float for `{raw}`");
        };
        assert_eq!(cf.to_bits(), CANONICAL_NAN_BITS, "raw={raw:?}");
    }

    // Exact -0.0 vs +0.0 bit preservation.
    let neg_zero_bits = (-0.0_f64).to_bits();
    let pos_zero_bits = 0.0_f64.to_bits();
    for raw in [
        "-0.0",
        "-0.",
        "-.0",
        "-0e0",
        "-1e-400",
        "-0e+99999999999999999999",
        "-1e-99999999999999999999",
    ] {
        let CanonicalValue::Float(cf) = resolve_scalar(raw, ScalarStyle::Plain, None, &sp).unwrap()
        else {
            panic!("expected Float for `{raw}`");
        };
        assert_eq!(cf.to_bits(), neg_zero_bits, "raw={raw:?}");
    }
    for raw in [
        "0.0",
        "+0.0",
        "0.",
        ".0",
        "0e0",
        "1e-400",
        "0e+99999999999999999999",
        "1e-99999999999999999999",
    ] {
        let CanonicalValue::Float(cf) = resolve_scalar(raw, ScalarStyle::Plain, None, &sp).unwrap()
        else {
            panic!("expected Float for `{raw}`");
        };
        assert_eq!(cf.to_bits(), pos_zero_bits, "raw={raw:?}");
    }

    // Scientific notation, extreme IEEE-754 values, and high-precision decimals.
    for (raw, expected) in [
        (".5", 0.5_f64),
        ("+.5", 0.5),
        ("-.5", -0.5),
        ("5.", 5.0),
        ("+5.", 5.0),
        ("-5.", -5.0),
        ("1e5", 1e5),
        ("1E5", 1e5),
        ("1e+5", 1e5),
        ("1e-5", 1e-5),
        ("1.e5", 1e5),
        (".5e-2", 0.005),
        ("5e-324", f64::from_bits(1)),
        ("1.7976931348623157e308", f64::MAX),
        ("1e400", f64::INFINITY),
        ("-1e400", f64::NEG_INFINITY),
        ("1e99999999999999999999", f64::INFINITY),
        ("-1e99999999999999999999", f64::NEG_INFINITY),
    ] {
        assert_eq!(
            resolve_scalar(raw, ScalarStyle::Plain, None, &sp).unwrap(),
            CanonicalValue::Float(CanonicalFloat::from_f64(expected)),
            "raw={raw:?}"
        );
    }

    let f_03 = parse_yaml_float("0.3").unwrap();
    let f_03_plus = parse_yaml_float("0.30000000000000004").unwrap();
    assert_ne!(f_03, f_03_plus);
    assert_ne!(f_03.to_bits(), f_03_plus.to_bits());

    let f_1 = parse_yaml_float("1.0").unwrap();
    let f_1_eps = parse_yaml_float("1.0000000000000002").unwrap();
    assert_ne!(f_1, f_1_eps);

    // Non-YAML-1.2 float spellings must fall back to String when untagged plain.
    for raw in [
        ".", "+.", "-.", ".e5", "1e", "1e+", "1e-", "1_0.5", "+.nan", "-.nan", ".Nan", ".iNf",
        "NaN", "nan", "inf", "-inf", "Infinity", "1.2.3",
    ] {
        assert_eq!(
            resolve_scalar(raw, ScalarStyle::Plain, None, &sp).unwrap(),
            CanonicalValue::String(raw.into()),
            "raw={raw:?}"
        );
    }
}

#[test]
fn explicit_core_schema_tags_verbatim_directives_and_non_specific_bang() {
    let yaml = "\
%TAG !y! tag:yaml.org,2002:
%TAG !split! tag:yaml.org,2002:i
---
s_short: !!str 123
s_verb: !<tag:yaml.org,2002:str> true
s_dir: !y!str null
s_bang_num: ! 123
s_bang_empty: !
i_short: !!int \"0x10\"
i_verb: !<tag:yaml.org,2002:int> '42'
i_split: !split!nt 0o77
i_block: !!int |-
  -99
f_int: !!float \"42\"
f_neg_zero: !!float \"-0\"
f_verb_inf: !<tag:yaml.org,2002:float> \"-.Inf\"
f_verb_nan: !<tag:yaml.org,2002:float> .NaN
b_short: !!bool \"TRUE\"
b_verb: !<tag:yaml.org,2002:bool> 'False'
n_short: !!null \"\"
n_verb: !<tag:yaml.org,2002:null> \"~\"
n_empty: !!null
";
    let (_, scalars) = parse_scalars(yaml);
    let resolve_key = |key: &str| {
        let s = find_mapping_value(&scalars, key);
        resolve_scalar(&s.value, s.style, s.tag.as_ref(), &s.span)
            .unwrap_or_else(|e| panic!("key `{key}` failed unexpectedly: {e}"))
    };

    assert_eq!(resolve_key("s_short"), CanonicalValue::String("123".into()));
    assert_eq!(resolve_key("s_verb"), CanonicalValue::String("true".into()));
    assert_eq!(resolve_key("s_dir"), CanonicalValue::String("null".into()));
    assert_eq!(
        resolve_key("s_bang_num"),
        CanonicalValue::String("123".into())
    );
    assert_eq!(
        resolve_key("s_bang_empty"),
        CanonicalValue::String(String::new())
    );
    assert_eq!(resolve_key("i_short"), CanonicalValue::Int(16));
    assert_eq!(resolve_key("i_verb"), CanonicalValue::Int(42));
    assert_eq!(resolve_key("i_split"), CanonicalValue::Int(0o77));
    assert_eq!(resolve_key("i_block"), CanonicalValue::Int(-99));
    assert_eq!(
        resolve_key("f_int"),
        CanonicalValue::Float(CanonicalFloat::from_f64(42.0))
    );
    assert_eq!(
        resolve_key("f_neg_zero"),
        CanonicalValue::Float(CanonicalFloat::from_bits((-0.0_f64).to_bits()))
    );
    assert_eq!(
        resolve_key("f_verb_inf"),
        CanonicalValue::Float(CanonicalFloat::from_f64(f64::NEG_INFINITY))
    );
    assert_eq!(
        resolve_key("f_verb_nan"),
        CanonicalValue::Float(CanonicalFloat::from_bits(CANONICAL_NAN_BITS))
    );
    assert_eq!(resolve_key("b_short"), CanonicalValue::Bool(true));
    assert_eq!(resolve_key("b_verb"), CanonicalValue::Bool(false));
    assert_eq!(resolve_key("n_short"), CanonicalValue::Null);
    assert_eq!(resolve_key("n_verb"), CanonicalValue::Null);
    assert_eq!(resolve_key("n_empty"), CanonicalValue::Null);
}

#[test]
fn invalid_tagged_scalars_and_unknown_tags_fail_closed_with_exact_span() {
    let invalid_cases = [
        ("a: !!int \"abc\"\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !!int \"1.5\"\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !!int \"1_000\"\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !!int \"-0x10\"\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !!int\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        (
            "a: !!int |\n  42\n", // clip adds trailing '\n', invalid for !!int
            "YAML_INVALID_TAGGED_SCALAR",
            1,
        ),
        (
            "a: !!int \"170141183460469231731687303715884105728\"\n",
            "YAML_INT_OVERFLOW",
            1,
        ),
        (
            "a: !<tag:yaml.org,2002:int> 0x80000000000000000000000000000000\n",
            "YAML_INT_OVERFLOW",
            1,
        ),
        ("a: !!float \"nope\"\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !!float \"NaN\"\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !!float \"inf\"\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !!float \"-.nan\"\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !!float \"0x10\"\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !!float \".\"\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !!float\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !!bool \"yes\"\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !!bool \"1\"\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !!bool \"tRuE\"\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !!bool\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !!null \"non-null\"\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !!null \"nil\"\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !!null \" \"\n", "YAML_INVALID_TAGGED_SCALAR", 1),
        ("a: !custom 123\n", "YAML_UNKNOWN_TAG", 1),
        ("a: !!binary \"YWJj\"\n", "YAML_UNKNOWN_TAG", 1),
        ("a: !!timestamp \"2024-01-01\"\n", "YAML_UNKNOWN_TAG", 1),
        ("a: !!seq \"x\"\n", "YAML_UNKNOWN_TAG", 1),
        ("a: !!map \"x\"\n", "YAML_UNKNOWN_TAG", 1),
        ("a: !<tag:example.com,2024:foo> 1\n", "YAML_UNKNOWN_TAG", 1),
        (
            "%TAG !! tag:example.com,2024:\n---\na: !!str \"x\"\n",
            "YAML_UNKNOWN_TAG",
            3,
        ),
        ("%TAG !x! !!\n---\na: !x!str \"x\"\n", "YAML_UNKNOWN_TAG", 3),
    ];

    for (yaml, expected_code, expected_line) in invalid_cases {
        let (_, scalars) = parse_scalars(yaml);
        let a = find_mapping_value(&scalars, "a");
        let diag = resolve_scalar(&a.value, a.style, a.tag.as_ref(), &a.span)
            .expect_err(&format!("expected error for yaml={yaml:?}"));
        assert_eq!(diag.exit_code, ExitCode::InputOrUsage, "yaml={yaml:?}");
        assert_eq!(diag.code, expected_code, "yaml={yaml:?}");
        assert_eq!(diag.spans, vec![a.span.clone()], "yaml={yaml:?}");
        assert_eq!(diag.spans[0].line, expected_line, "yaml={yaml:?}");
    }

    // Verify canonical_tag_name helper directly for all handle/suffix shapes.
    assert_eq!(
        canonical_tag_name(&Tag {
            handle: "tag:yaml.org,2002:".into(),
            suffix: "str".into()
        }),
        "tag:yaml.org,2002:str"
    );
    assert_eq!(
        canonical_tag_name(&Tag {
            handle: String::new(),
            suffix: "tag:yaml.org,2002:int".into()
        }),
        "tag:yaml.org,2002:int"
    );
    assert_eq!(
        canonical_tag_name(&Tag {
            handle: "!".into(),
            suffix: String::new()
        }),
        "!"
    );
    // Manual Tag { handle: "!", suffix: "" } must NOT be misclassified as non-specific `!`.
    let bogus_local = Tag {
        handle: "!".into(),
        suffix: String::new(),
    };
    let diag = resolve_scalar(
        "123",
        ScalarStyle::Plain,
        Some(&bogus_local),
        &dummy_span(1),
    )
    .expect_err("handle `!` with empty suffix is not non-specific tag");
    assert_eq!(diag.exit_code, ExitCode::InputOrUsage);
    assert_eq!(diag.code, "YAML_UNKNOWN_TAG");

    // Multi-byte UTF-8 invalid tagged scalar longer than preview cap truncates safely.
    let long_utf8 = "é😀".repeat(50);
    let int_tag = Tag {
        handle: "tag:yaml.org,2002:".into(),
        suffix: "int".into(),
    };
    let long_diag = resolve_scalar(
        &long_utf8,
        ScalarStyle::DoubleQuoted,
        Some(&int_tag),
        &dummy_span(4),
    )
    .expect_err("long non-int must fail");
    assert_eq!(long_diag.exit_code, ExitCode::InputOrUsage);
    assert_eq!(long_diag.code, "YAML_INVALID_TAGGED_SCALAR");
    assert!(long_diag.message.contains("..."));
}
