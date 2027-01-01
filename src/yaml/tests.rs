use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::model::{CanonicalFloat, CanonicalValue as CV, ExitCode, Node, Span};
use crate::yaml::{load_dir, parse_yaml_str, MAX_NESTING_DEPTH};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("routediff-yaml-{label}-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let p = self.0.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("create parent dirs");
        }
        fs::write(&p, bytes).expect("write fixture file");
        p
    }
}

#[cfg(unix)]
fn restore_perms_recursive(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return;
        }
        if meta.is_dir() {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
            if let Ok(rd) = fs::read_dir(path) {
                for entry in rd.flatten() {
                    restore_perms_recursive(&entry.path());
                }
            }
        } else {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        #[cfg(unix)]
        restore_perms_recursive(&self.0);
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn map_get<'a>(node: &'a Node, key: &str) -> (&'a Node, &'a Node) {
    let CV::Map(m) = &node.value else {
        panic!("expected Map, got {:?}", node.value);
    };
    let probe = Node {
        value: CV::String(key.to_owned()),
        span: None,
    };
    m.get_key_value(&probe)
        .unwrap_or_else(|| panic!("missing key `{key}` in {m:?}"))
}

fn seq_items(node: &Node) -> &[Node] {
    let CV::Seq(v) = &node.value else {
        panic!("expected Seq, got {:?}", node.value);
    };
    v
}

fn assert_slice(src: &str, sp: &Span, expected: &str, line: usize, end_line: usize) {
    assert_eq!(
        &src[sp.byte_start..sp.byte_end],
        expected,
        "wrong slice for span {sp:?}"
    );
    assert_eq!(sp.line, line, "wrong start line for span {sp:?}");
    assert_eq!(sp.end_line, end_line, "wrong end line for span {sp:?}");
}

#[test]
fn nested_maps_seqs_and_scalars_retain_exact_spans_separate_from_identity() {
    let yaml = concat!(
        "# café → route\n",
        "apiVersion: networking.k8s.io/v1\n",
        "metadata:\n",
        "  name: \"web\" # \"quoted comment\"\n",
        "  note: 'it''s' # 'single comment'\n",
        "spec:\n",
        "  rules:\n",
        "  - host: shop.test\n",
        "    paths: ['/a', \"/b\"] # trailing\n",
        "    extra: {k: 1, m: [a: 2]} # flow\n",
        "    empty_map: {}\n",
        "    empty_seq: []\n",
        "    empty_val:\n",
        "  tail: ok\n",
    );
    let docs = parse_yaml_str("routes/shop.yaml", yaml).expect("valid YAML");
    assert_eq!(docs.len(), 1);
    let doc = &docs[0];
    assert_eq!(doc.file, "routes/shop.yaml");
    assert_eq!(doc.doc_index, 0);
    let root = doc.root.as_ref().expect("root node");
    let root_sp = root.span.as_ref().unwrap();
    assert_eq!(root_sp.line, 2);
    assert_eq!(root_sp.end_line, 14);
    assert!(yaml[root_sp.byte_start..root_sp.byte_end].starts_with("apiVersion:"));
    assert!(yaml[root_sp.byte_start..root_sp.byte_end].ends_with("tail: ok"));

    let (meta_k, meta_v) = map_get(root, "metadata");
    assert_slice(yaml, meta_k.span.as_ref().unwrap(), "metadata", 3, 3);
    assert_slice(
        yaml,
        meta_v.span.as_ref().unwrap(),
        "name: \"web\" # \"quoted comment\"\n  note: 'it''s'",
        4,
        5,
    );
    let (_, name_v) = map_get(meta_v, "name");
    assert_eq!(name_v.value, CV::String("web".into()));
    assert_slice(yaml, name_v.span.as_ref().unwrap(), "\"web\"", 4, 4);

    let (_, note_v) = map_get(meta_v, "note");
    assert_eq!(note_v.value, CV::String("it's".into()));
    assert_slice(yaml, note_v.span.as_ref().unwrap(), "'it''s'", 5, 5);

    let (_, spec_v) = map_get(root, "spec");
    let (_, rules_v) = map_get(spec_v, "rules");
    let rules_sp = rules_v.span.as_ref().unwrap();
    assert_eq!(rules_sp.line, 8);
    assert_eq!(rules_sp.end_line, 13);
    assert!(yaml[rules_sp.byte_start..rules_sp.byte_end].starts_with("- host: shop.test"));

    let rule0 = &seq_items(rules_v)[0];
    let (_, paths_v) = map_get(rule0, "paths");
    assert_slice(yaml, paths_v.span.as_ref().unwrap(), "['/a', \"/b\"]", 9, 9);
    assert_slice(
        yaml,
        seq_items(paths_v)[0].span.as_ref().unwrap(),
        "'/a'",
        9,
        9,
    );
    assert_slice(
        yaml,
        seq_items(paths_v)[1].span.as_ref().unwrap(),
        "\"/b\"",
        9,
        9,
    );

    let (_, extra_v) = map_get(rule0, "extra");
    assert_slice(
        yaml,
        extra_v.span.as_ref().unwrap(),
        "{k: 1, m: [a: 2]}",
        10,
        10,
    );
    let (_, m_v) = map_get(extra_v, "m");
    assert_slice(yaml, m_v.span.as_ref().unwrap(), "[a: 2]", 10, 10);
    let imp_map = &seq_items(m_v)[0];
    assert_slice(yaml, imp_map.span.as_ref().unwrap(), "a: 2", 10, 10);

    let (_, empty_map) = map_get(rule0, "empty_map");
    assert_slice(yaml, empty_map.span.as_ref().unwrap(), "{}", 11, 11);
    let (_, empty_seq) = map_get(rule0, "empty_seq");
    assert_slice(yaml, empty_seq.span.as_ref().unwrap(), "[]", 12, 12);
    let (_, empty_val) = map_get(rule0, "empty_val");
    assert_eq!(empty_val.value, CV::Null);
    assert_eq!(empty_val.span.as_ref().unwrap().line, 13);
    assert_eq!(empty_val.span.as_ref().unwrap().end_line, 13);

    // Same canonical content in different key order, file, and doc_index yields identical Node & JSON
    let reordered = concat!(
        "---\n",
        "---\n",
        "spec:\n",
        "  tail: ok\n",
        "  rules:\n",
        "    - empty_val:\n",
        "      empty_seq: []\n",
        "      empty_map: {}\n",
        "      extra:\n",
        "        m:\n",
        "          - a: 2\n",
        "        k: 1\n",
        "      paths:\n",
        "        - /a\n",
        "        - /b\n",
        "      host: shop.test\n",
        "metadata:\n",
        "  note: \"it's\"\n",
        "  name: web\n",
        "apiVersion: networking.k8s.io/v1\n",
    );
    let docs2 = parse_yaml_str("other.yaml", reordered).expect("reordered YAML");
    let root2 = docs2[1].root.as_ref().unwrap();
    assert_ne!(root.span, root2.span);
    assert_eq!(root, root2);
    assert_eq!(
        root.to_canonical_json().unwrap(),
        root2.to_canonical_json().unwrap()
    );
}

#[test]
fn nested_block_sequence_in_sequence_preserves_inner_dash_span() {
    let yaml = "- - a\n  - b\n- c\n";
    let docs = parse_yaml_str("seq.yaml", yaml).expect("valid nested seq");
    let root = docs[0].root.as_ref().unwrap();
    assert_slice(yaml, root.span.as_ref().unwrap(), "- - a\n  - b\n- c", 1, 3);
    let inner = &seq_items(root)[0];
    assert_slice(yaml, inner.span.as_ref().unwrap(), "- a\n  - b", 1, 2);

    let yaml2 = "items:\n- - a\n  - b\nnext: 1\n";
    let docs2 = parse_yaml_str("seq2.yaml", yaml2).expect("indentless nested seq");
    let (_, items) = map_get(docs2[0].root.as_ref().unwrap(), "items");
    assert_slice(yaml2, items.span.as_ref().unwrap(), "- - a\n  - b", 2, 3);
    let inner2 = &seq_items(items)[0];
    assert_slice(yaml2, inner2.span.as_ref().unwrap(), "- a\n  - b", 2, 3);
}

#[test]
fn reserved_directive_with_multibyte_utf8_and_bom_preserve_exact_spans() {
    let yaml = "%FOO café →\n---\nclé: valeur\n";
    let docs = parse_yaml_str("dir.yaml", yaml).expect("reserved directive");
    let (k, v) = map_get(docs[0].root.as_ref().unwrap(), "clé");
    assert_slice(yaml, k.span.as_ref().unwrap(), "clé", 3, 3);
    assert_slice(yaml, v.span.as_ref().unwrap(), "valeur", 3, 3);

    let bom_yaml = "\u{FEFF}key: val\n";
    let bom_docs = parse_yaml_str("bom.yaml", bom_yaml).expect("UTF-8 BOM");
    let (bk, bv) = map_get(bom_docs[0].root.as_ref().unwrap(), "key");
    assert_slice(bom_yaml, bk.span.as_ref().unwrap(), "key", 1, 1);
    assert_eq!(bk.span.as_ref().unwrap().byte_start, 3);
    assert_slice(bom_yaml, bv.span.as_ref().unwrap(), "val", 1, 1);
}

#[test]
fn nested_block_scalars_exact_spans_across_styles_chomping_and_indents() {
    let yaml = concat!(
        "outer:\n",
        "  lit: | # +2 comment\n",
        "    line1\n",
        "    line2\n",
        "  strip: |-\n",
        "    trimmed\n",
        "\n",
        "  keep: |+\n",
        "    kept\n",
        "\n",
        "  folded: >2-\n",
        "      folded_a\n",
        "      folded_b\n",
        "  seq:\n",
        "    - |\n",
        "      item1\n",
        "      item2\n",
        "    - inner:\n",
        "        code: >+2\n",
        "            café\n",
        "\n",
        "      after: 1\n",
        "  empty_clip: | # empty\n",
        "  empty_keep: |+\n",
        "\n",
        "  pad: |2\n",
        "    head\n",
        "      \n",
        "sibling: done\n",
    );
    let docs = parse_yaml_str("blocks.yaml", yaml).expect("valid block scalars");
    let root = docs[0].root.as_ref().unwrap();
    let (_, outer) = map_get(root, "outer");

    let (_, lit) = map_get(outer, "lit");
    assert_eq!(lit.value, CV::String("line1\nline2\n".into()));
    assert_slice(
        yaml,
        lit.span.as_ref().unwrap(),
        "| # +2 comment\n    line1\n    line2",
        2,
        4,
    );

    let (_, strip) = map_get(outer, "strip");
    assert_eq!(strip.value, CV::String("trimmed".into()));
    assert_slice(yaml, strip.span.as_ref().unwrap(), "|-\n    trimmed", 5, 6);

    let (_, keep) = map_get(outer, "keep");
    assert_eq!(keep.value, CV::String("kept\n\n".into()));
    assert_slice(yaml, keep.span.as_ref().unwrap(), "|+\n    kept\n\n", 8, 10);

    let (_, folded) = map_get(outer, "folded");
    assert_eq!(folded.value, CV::String("  folded_a\n  folded_b".into()));
    assert_slice(
        yaml,
        folded.span.as_ref().unwrap(),
        ">2-\n      folded_a\n      folded_b",
        11,
        13,
    );

    let (_, seq) = map_get(outer, "seq");
    let items = seq_items(seq);
    assert_eq!(items[0].value, CV::String("item1\nitem2\n".into()));
    assert_slice(
        yaml,
        items[0].span.as_ref().unwrap(),
        "|\n      item1\n      item2",
        15,
        17,
    );

    let (_, inner) = map_get(&items[1], "inner");
    let (_, code) = map_get(inner, "code");
    assert_eq!(code.value, CV::String("  café\n\n".into()));
    assert_slice(
        yaml,
        code.span.as_ref().unwrap(),
        ">+2\n            café\n\n",
        19,
        21,
    );
    // Parent `inner` map must NOT bleed onto line 22 (`after: 1`)
    assert_eq!(inner.span.as_ref().unwrap().line, 19);
    assert_eq!(inner.span.as_ref().unwrap().end_line, 21);

    let (_, empty_clip) = map_get(outer, "empty_clip");
    assert_eq!(empty_clip.value, CV::String(String::new()));
    assert_slice(yaml, empty_clip.span.as_ref().unwrap(), "|", 23, 23);

    let (_, empty_keep) = map_get(outer, "empty_keep");
    assert_eq!(empty_keep.value, CV::String("\n".into()));
    assert_slice(yaml, empty_keep.span.as_ref().unwrap(), "|+\n\n", 24, 25);

    let (_, pad) = map_get(outer, "pad");
    assert_eq!(pad.value, CV::String("head\n  \n".into()));
    assert_slice(
        yaml,
        pad.span.as_ref().unwrap(),
        "|2\n    head\n      ",
        26,
        28,
    );
    // `outer` must end at line 28, NOT bleed into line 29 (`sibling: done`)
    assert_eq!(outer.span.as_ref().unwrap().line, 2);
    assert_eq!(outer.span.as_ref().unwrap().end_line, 28);

    // Block scalar at EOF without trailing newline, with explicit tag & anchor, and with keep spaces
    let eof_no_nl = "a: &anc !!str |\n  hello";
    let d1 = parse_yaml_str("eof.yaml", eof_no_nl).unwrap();
    let (_, a) = map_get(d1[0].root.as_ref().unwrap(), "a");
    assert_eq!(a.value, CV::String("hello\n".into()));
    assert_slice(
        eof_no_nl,
        a.span.as_ref().unwrap(),
        "&anc !!str |\n  hello",
        1,
        2,
    );

    let eof_keep_ws = "a: |+\n  hi\n  ";
    let d2 = parse_yaml_str("eof_ws.yaml", eof_keep_ws).unwrap();
    let (_, a2) = map_get(d2[0].root.as_ref().unwrap(), "a");
    assert_eq!(a2.value, CV::String("hi\n\n".into()));
    assert_slice(eof_keep_ws, a2.span.as_ref().unwrap(), "|+\n  hi\n  ", 1, 3);

    let eof_keep_short_ws = "a: |+\n  hi\n ";
    let d3 = parse_yaml_str("eof_short.yaml", eof_keep_short_ws).unwrap();
    let (_, a3) = map_get(d3[0].root.as_ref().unwrap(), "a");
    assert_eq!(a3.value, CV::String("hi\n".into()));
    assert_slice(
        eof_keep_short_ws,
        a3.span.as_ref().unwrap(),
        "|+\n  hi",
        1,
        2,
    );

    // Block scalar with tab in content, leading blank line + explicit indent, and keep blank+ws EOF
    let tab_blk = "a: |\n  \ttabbed\nb: 1\n";
    let d4 = parse_yaml_str("tab_blk.yaml", tab_blk).unwrap();
    let (_, a4) = map_get(d4[0].root.as_ref().unwrap(), "a");
    assert_eq!(a4.value, CV::String("\ttabbed\n".into()));
    assert_slice(tab_blk, a4.span.as_ref().unwrap(), "|\n  \ttabbed", 1, 2);

    let lead_fold = "a: >2\n\n    indented\n  normal\nb: 1\n";
    let d5 = parse_yaml_str("lead_fold.yaml", lead_fold).unwrap();
    let (_, a5) = map_get(d5[0].root.as_ref().unwrap(), "a");
    assert_eq!(a5.value, CV::String("\n  indented\nnormal\n".into()));
    assert_slice(
        lead_fold,
        a5.span.as_ref().unwrap(),
        ">2\n\n    indented\n  normal",
        1,
        4,
    );

    let keep_blank_then_ws = "a: |+\n\n  ";
    let d6 = parse_yaml_str("keep_ws.yaml", keep_blank_then_ws).unwrap();
    let (_, a6) = map_get(d6[0].root.as_ref().unwrap(), "a");
    assert_eq!(a6.value, CV::String("\n".into()));
    assert_slice(
        keep_blank_then_ws,
        a6.span.as_ref().unwrap(),
        "|+\n\n",
        1,
        2,
    );
}

#[test]
fn complex_keys_tagged_empty_scalars_and_reanchored_names_work_cleanly() {
    let yaml = concat!(
        "? [k1, k2]\n",
        ": 1\n",
        "empty_str: !!str # comment\n",
        "tagged_quote: !!str # \"fake quote\"\n",
        "  \"real\" # \"trailing\"\n",
        "re1: &r\n",
        "  nested: 1\n",
        "re2: &r scalar_ok\n",
        "use_re: *r\n",
    );
    let docs = parse_yaml_str("complex.yaml", yaml).expect("valid complex YAML");
    let root = docs[0].root.as_ref().unwrap();
    let (_, empty_str) = map_get(root, "empty_str");
    assert_eq!(empty_str.value, CV::String(String::new()));
    assert_slice(yaml, empty_str.span.as_ref().unwrap(), "!!str", 3, 3);

    let (_, tq) = map_get(root, "tagged_quote");
    assert_eq!(tq.value, CV::String("real".into()));
    assert_slice(
        yaml,
        tq.span.as_ref().unwrap(),
        "!!str # \"fake quote\"\n  \"real\"",
        4,
        5,
    );

    let (_, use_re) = map_get(root, "use_re");
    assert_eq!(use_re.value, CV::String("scalar_ok".into()));
    assert_slice(yaml, use_re.span.as_ref().unwrap(), "*r", 9, 9);

    // Re-anchoring from scalar to collection must reject subsequent alias
    let bad_re = "a: &r ok\nb: &r\n  x: 1\nc: *r\n";
    let err = parse_yaml_str("bad_re.yaml", bad_re).unwrap_err();
    assert_eq!(err.exit_code, ExitCode::InputOrUsage);
    assert_eq!(err.code, "YAML_COLLECTION_ALIAS");
    assert_slice(bad_re, &err.spans[0], "*r", 4, 4);
}

#[test]
fn aliases_and_anchors_scalar_safe_collection_cyclic_unresolved_fail_closed() {
    // Scalar anchor + alias retains exact alias span and tagged value
    let ok_yaml = "host: &h !!str 123\ncopy: *h\nunused: &u\n  k: 1\n";
    let docs = parse_yaml_str("alias.yaml", ok_yaml).expect("scalar alias allowed");
    let root = docs[0].root.as_ref().unwrap();
    let (_, host) = map_get(root, "host");
    let (_, copy) = map_get(root, "copy");
    assert_eq!(host.value, CV::String("123".into()));
    assert_eq!(copy.value, CV::String("123".into()));
    assert_slice(ok_yaml, copy.span.as_ref().unwrap(), "*h", 2, 2);

    // Collection alias (mapping) fails closed citing exact alias span
    let map_alias = "defaults: &def\n  port: 80\nsvc: *def\n";
    let err = parse_yaml_str("col_map.yaml", map_alias).unwrap_err();
    assert_eq!(err.exit_code, ExitCode::InputOrUsage);
    assert_eq!(err.code, "YAML_COLLECTION_ALIAS");
    assert_slice(map_alias, &err.spans[0], "*def", 3, 3);

    // Collection alias (sequence / billion laughs bomb) fails closed immediately
    let bomb = concat!(
        "a: &a [x, x, x, x]\n",
        "b: &b [*a, *a, *a, *a]\n",
        "c: &c [*b, *b, *b, *b]\n",
    );
    let err = parse_yaml_str("bomb.yaml", bomb).unwrap_err();
    assert_eq!(err.exit_code, ExitCode::InputOrUsage);
    assert_eq!(err.code, "YAML_COLLECTION_ALIAS");
    assert_slice(bomb, &err.spans[0], "*a", 2, 2);

    // Cyclic mapping & cyclic sequence aliases fail closed citing exact alias span
    let cyc_map = "root: &self\n  child: *self\n";
    let err = parse_yaml_str("cyc_map.yaml", cyc_map).unwrap_err();
    assert_eq!(err.exit_code, ExitCode::InputOrUsage);
    assert_eq!(err.code, "YAML_COLLECTION_ALIAS");
    assert_slice(cyc_map, &err.spans[0], "*self", 2, 2);

    let cyc_seq = "&loop [*loop]\n";
    let err = parse_yaml_str("cyc_seq.yaml", cyc_seq).unwrap_err();
    assert_eq!(err.exit_code, ExitCode::InputOrUsage);
    assert_eq!(err.code, "YAML_COLLECTION_ALIAS");
    assert_slice(cyc_seq, &err.spans[0], "*loop", 1, 1);

    // Unresolved alias (including multi-byte UTF-8 name) fails closed citing full `*name` span
    let unres = "# café\nval: *missing_é\n";
    let err = parse_yaml_str("unres.yaml", unres).unwrap_err();
    assert_eq!(err.exit_code, ExitCode::InputOrUsage);
    assert_slice(unres, &err.spans[0], "*missing_é", 2, 2);

    // Cross-document alias MUST NOT leak across documents
    let xdoc = "---\na: &x hello\n---\nb: *x\n";
    let err = parse_yaml_str("xdoc.yaml", xdoc).unwrap_err();
    assert_eq!(err.exit_code, ExitCode::InputOrUsage);
    assert_eq!(err.code, "YAML_UNRESOLVED_ALIAS");
    assert_eq!(err.spans[0].doc_index, 1);
    assert_slice(xdoc, &err.spans[0], "*x", 4, 4);

    // Scalar alias amplification limit fails closed
    let mut big_scalar = String::from("big: &b \"");
    big_scalar.push_str(&"x".repeat(4096));
    big_scalar.push_str("\"\nitems:\n");
    for _ in 0..300 {
        big_scalar.push_str("  - *b\n");
    }
    let err = parse_yaml_str("amp.yaml", &big_scalar).unwrap_err();
    assert_eq!(err.exit_code, ExitCode::InputOrUsage);
    assert_eq!(err.code, "YAML_ALIAS_LIMIT");
    assert_eq!(
        &big_scalar[err.spans[0].byte_start..err.spans[0].byte_end],
        "*b"
    );

    // Duplicate mapping keys (direct and via alias / canonical int equivalence) fail closed with both spans
    let dup = "a: 1\na: 2\n";
    let err = parse_yaml_str("dup.yaml", dup).unwrap_err();
    assert_eq!(err.exit_code, ExitCode::InputOrUsage);
    assert_eq!(err.code, "DUPLICATE_YAML_KEY");
    assert_eq!(err.spans.len(), 2);
    assert_slice(dup, &err.spans[0], "a", 1, 1);
    assert_slice(dup, &err.spans[1], "a", 2, 2);

    let dup_equiv = "1: first\n0x1: second\n";
    let err = parse_yaml_str("dup_eq.yaml", dup_equiv).unwrap_err();
    assert_eq!(err.exit_code, ExitCode::InputOrUsage);
    assert_eq!(err.code, "DUPLICATE_YAML_KEY");
    assert_eq!(err.spans.len(), 2);
}

#[test]
fn empty_documents_preserve_exact_doc_index_alignment() {
    assert!(parse_yaml_str("empty.yaml", "").unwrap().is_empty());
    assert!(parse_yaml_str("comments.yaml", "# only\n# comments\n")
        .unwrap()
        .is_empty());

    // Stream prefix comment before first `---` is doc 0
    let prefixed = parse_yaml_str("pre.yaml", "# header\n---\na: 1\n").unwrap();
    assert_eq!(prefixed.len(), 1);
    assert_eq!(prefixed[0].doc_index, 0);
    assert_eq!(
        prefixed[0]
            .root
            .as_ref()
            .unwrap()
            .span
            .as_ref()
            .unwrap()
            .doc_index,
        0
    );

    // Mix of consecutive `---`, comment-only doc, `--- ...`, real docs, explicit null, and trailing `---`
    let stream = concat!(
        "---\n",
        "# comment-only doc 0\n",
        "---\n",
        "---\n",
        "...\n",
        "first: 1\n",
        "---\n",
        "null\n",
        "...\n",
        "---\n",
        "second: 2\n",
        "---\n",
    );
    let docs = parse_yaml_str("multi.yaml", stream).unwrap();
    let summary: Vec<(usize, bool, usize)> = docs
        .iter()
        .map(|d| (d.doc_index, d.root.is_some(), d.span.line))
        .collect();
    assert_eq!(
        summary,
        vec![
            (0, false, 1),  // `---` + comment-only
            (1, false, 3),  // consecutive `---`
            (2, false, 4),  // `--- ...`
            (3, true, 6),   // `first: 1`
            (4, true, 8),   // explicit `null`
            (5, true, 11),  // `second: 2` (no phantom doc after `...`)
            (6, false, 12)  // trailing `---`
        ]
    );
    assert_eq!(
        docs[3]
            .root
            .as_ref()
            .unwrap()
            .span
            .as_ref()
            .unwrap()
            .doc_index,
        3
    );
    assert_eq!(docs[4].root.as_ref().unwrap().value, CV::Null);
    assert_slice(stream, &docs[4].span, "null", 8, 8);
    assert_eq!(
        docs[5]
            .root
            .as_ref()
            .unwrap()
            .span
            .as_ref()
            .unwrap()
            .doc_index,
        5
    );
    assert_slice(stream, &docs[6].span, "---", 12, 12);

    // Error after empty docs reports exact aligned doc_index (0: ---, 1: --- ..., 2: --- @bad)
    let err_stream = "---\n---\n...\n---\n@bad\n";
    let err = parse_yaml_str("err_doc.yaml", err_stream).unwrap_err();
    assert_eq!(err.exit_code, ExitCode::InputOrUsage);
    assert_eq!(err.spans[0].doc_index, 2);
    assert_slice(err_stream, &err.spans[0], "@", 5, 5);

    // Trailing bare `---` without trailing newline preserves doc_index and exact span
    let bare_tail = "a: 1\n---";
    let tail_docs = parse_yaml_str("tail.yaml", bare_tail).unwrap();
    assert_eq!(tail_docs.len(), 2);
    assert_eq!(tail_docs[1].doc_index, 1);
    assert!(tail_docs[1].root.is_none());
    assert_slice(bare_tail, &tail_docs[1].span, "---", 2, 2);
}

#[test]
fn standalone_cr_and_mixed_line_endings_keep_exact_lines_and_bytes() {
    let cr = "a: 1\rb: café\rblk: |\r  one\r  two\rd: 4\r";
    let docs = parse_yaml_str("cr.yaml", cr).expect("standalone CR YAML");
    let root = docs[0].root.as_ref().unwrap();
    let (_, a) = map_get(root, "a");
    let (_, b) = map_get(root, "b");
    let (_, blk) = map_get(root, "blk");
    let (_, d) = map_get(root, "d");
    assert_slice(cr, a.span.as_ref().unwrap(), "1", 1, 1);
    assert_slice(cr, b.span.as_ref().unwrap(), "café", 2, 2);
    assert_eq!(blk.value, CV::String("one\ntwo\n".into()));
    assert_slice(cr, blk.span.as_ref().unwrap(), "|\r  one\r  two", 3, 5);
    assert_slice(cr, d.span.as_ref().unwrap(), "4", 6, 6);

    // Line 1: a: 1\r\n, Line 2: b: 2\r, Line 3: c: 3\n, Line 4: d: 4\r, Line 5: \r\n, Line 6: e: 5
    let mixed = "a: 1\r\nb: 2\rc: 3\nd: 4\r\r\ne: 5";
    let mdocs = parse_yaml_str("mixed.yaml", mixed).expect("mixed line endings");
    let mroot = mdocs[0].root.as_ref().unwrap();
    for (k, expected_line) in [("a", 1), ("b", 2), ("c", 3), ("d", 4), ("e", 6)] {
        let (_, v) = map_get(mroot, k);
        assert_eq!(v.span.as_ref().unwrap().line, expected_line, "key {k}");
        assert_eq!(v.span.as_ref().unwrap().end_line, expected_line, "key {k}");
    }

    let cr_err = "a: 1\rb: café\rc: @bad\r";
    let err = parse_yaml_str("cr_err.yaml", cr_err).unwrap_err();
    assert_eq!(err.exit_code, ExitCode::InputOrUsage);
    assert_slice(cr_err, &err.spans[0], "@", 3, 3);
}

#[test]
fn explicit_yaml_tags_valid_core_schema_and_fail_closed_invalid_or_custom() {
    let valid = concat!(
        "s_int: !!str 42\n",
        "s_bool: !!str true\n",
        "s_empty: !!str\n",
        "s_verb: !<tag:yaml.org,2002:str> 99\n",
        "s_nonspec: ! 123\n",
        "i_dec: !!int -42\n",
        "i_oct: !!int 0o755\n",
        "i_hex: !!int 0xFF\n",
        "i_quoted: !!int \"+170141183460469231731687303715884105727\"\n",
        "i_min: !!int -170141183460469231731687303715884105728\n",
        "f_int: !!float 42\n",
        "f_neg0: !!float -0\n",
        "b_t: !!bool TRUE\n",
        "b_f: !!bool False\n",
        "n_tilde: !!null ~\n",
        "n_empty: !!null \"\"\n",
        "m: !!map {k: 1}\n",
        "q: !!seq [1, 2]\n",
        "plain_yes: yes\n",
        "plain_inf_str: inf\n",
        "plain_nan_str: nan\n",
        "plain_leading_zero: 007\n",
    );
    let docs = parse_yaml_str("tags.yaml", valid).expect("valid core-schema tags");
    let root = docs[0].root.as_ref().unwrap();
    assert_eq!(map_get(root, "s_int").1.value, CV::String("42".into()));
    assert_eq!(map_get(root, "s_bool").1.value, CV::String("true".into()));
    assert_eq!(map_get(root, "s_empty").1.value, CV::String(String::new()));
    assert_eq!(map_get(root, "s_verb").1.value, CV::String("99".into()));
    assert_eq!(map_get(root, "s_nonspec").1.value, CV::String("123".into()));
    assert_eq!(map_get(root, "i_dec").1.value, CV::Int(-42));
    assert_eq!(map_get(root, "i_oct").1.value, CV::Int(0o755));
    assert_eq!(map_get(root, "i_hex").1.value, CV::Int(0xff));
    assert_eq!(map_get(root, "i_quoted").1.value, CV::Int(i128::MAX));
    assert_eq!(map_get(root, "i_min").1.value, CV::Int(i128::MIN));
    assert_eq!(
        map_get(root, "f_int").1.value,
        CV::Float(CanonicalFloat::from_f64(42.0))
    );
    assert_eq!(
        map_get(root, "f_neg0").1.value,
        CV::Float(CanonicalFloat::from_f64(-0.0))
    );
    assert_eq!(map_get(root, "b_t").1.value, CV::Bool(true));
    assert_eq!(map_get(root, "b_f").1.value, CV::Bool(false));
    assert_eq!(map_get(root, "n_tilde").1.value, CV::Null);
    assert_eq!(map_get(root, "n_empty").1.value, CV::Null);
    assert_eq!(map_get(root, "plain_yes").1.value, CV::String("yes".into()));
    assert_eq!(
        map_get(root, "plain_inf_str").1.value,
        CV::String("inf".into())
    );
    assert_eq!(
        map_get(root, "plain_nan_str").1.value,
        CV::String("nan".into())
    );
    assert_eq!(map_get(root, "plain_leading_zero").1.value, CV::Int(7));

    let invalid_cases = [
        ("a: !!int nope\n", "INVALID_YAML_SCALAR", 1),
        ("a: !!int 1.5\n", "INVALID_YAML_SCALAR", 1),
        ("a: !!int 0o8\n", "INVALID_YAML_SCALAR", 1),
        ("a: !!int -0x1\n", "INVALID_YAML_SCALAR", 1),
        ("a: !!int 1_000\n", "INVALID_YAML_SCALAR", 1),
        (
            "a: !!int 9999999999999999999999999999999999999999\n",
            "INVALID_YAML_SCALAR",
            1,
        ),
        (
            "a: 9999999999999999999999999999999999999999\n",
            "INVALID_YAML_SCALAR",
            1,
        ),
        ("a: !!float inf\n", "INVALID_YAML_SCALAR", 1),
        ("a: !!float nan\n", "INVALID_YAML_SCALAR", 1),
        ("a: !!float -.nan\n", "INVALID_YAML_SCALAR", 1),
        ("a: !!float .\n", "INVALID_YAML_SCALAR", 1),
        ("a: !!float 1e+\n", "INVALID_YAML_SCALAR", 1),
        ("a: !!bool yes\n", "INVALID_YAML_SCALAR", 1),
        ("a: !!bool 1\n", "INVALID_YAML_SCALAR", 1),
        ("a: !!null 0\n", "INVALID_YAML_SCALAR", 1),
        ("a: !custom val\n", "INVALID_YAML_TAG", 1),
        ("a: !<tag:example.com:x> val\n", "INVALID_YAML_TAG", 1),
        ("a: !!binary AA==\n", "INVALID_YAML_TAG", 1),
        ("a: !!timestamp 2025-01-01\n", "INVALID_YAML_TAG", 1),
        (
            "%TAG !! tag:example.com:\n---\na: !!str hi\n",
            "INVALID_YAML_TAG",
            3,
        ),
        ("a: !!str {k: 1}\n", "INVALID_YAML_TAG", 1),
        ("a: !!int [1]\n", "INVALID_YAML_TAG", 1),
        ("a: !!map [1]\n", "INVALID_YAML_TAG", 1),
        ("a: !!seq {k: 1}\n", "INVALID_YAML_TAG", 1),
        ("a: !!map \"x\"\n", "INVALID_YAML_TAG", 1),
        ("a: !!seq \"x\"\n", "INVALID_YAML_TAG", 1),
    ];
    for (src, code, line) in invalid_cases {
        let err =
            parse_yaml_str("bad_tag.yaml", src).expect_err(&format!("expected error for `{src}`"));
        assert_eq!(err.exit_code, ExitCode::InputOrUsage, "src={src}");
        assert_eq!(err.code, code, "src={src}");
        assert_eq!(err.spans[0].line, line, "src={src}");
    }
}

#[test]
fn nesting_depth_limit_enforced_without_stack_overflow() {
    // Exactly MAX_NESTING_DEPTH succeeds (flow seq, flow map, block seq, block map)
    let ok_seq = format!(
        "{}1{}",
        "[".repeat(MAX_NESTING_DEPTH),
        "]".repeat(MAX_NESTING_DEPTH)
    );
    assert!(parse_yaml_str("ok_seq.yaml", &ok_seq).is_ok());

    let mut ok_block_map = String::new();
    for i in 0..MAX_NESTING_DEPTH {
        ok_block_map.push_str(&"  ".repeat(i));
        ok_block_map.push_str("k:\n");
    }
    ok_block_map.push_str(&"  ".repeat(MAX_NESTING_DEPTH));
    ok_block_map.push_str("leaf\n");
    assert!(parse_yaml_str("ok_bmap.yaml", &ok_block_map).is_ok());

    // MAX_NESTING_DEPTH + 1 fails closed citing the exact (MAX_NESTING_DEPTH + 1)-th opener
    let bad_seq = format!(
        "{}1{}",
        "[".repeat(MAX_NESTING_DEPTH + 1),
        "]".repeat(MAX_NESTING_DEPTH + 1)
    );
    let err = parse_yaml_str("bad_seq.yaml", &bad_seq).unwrap_err();
    assert_eq!(err.exit_code, ExitCode::InputOrUsage);
    assert_eq!(err.code, "YAML_DEPTH_LIMIT");
    assert_eq!(err.spans[0].byte_start, MAX_NESTING_DEPTH);
    assert_slice(&bad_seq, &err.spans[0], "[", 1, 1);

    // Very deep block nesting (2000 levels) fails cleanly without stack overflow
    let mut deep_block = String::new();
    for i in 0..2000 {
        deep_block.push_str(&"  ".repeat(i));
        deep_block.push_str("k:\n");
    }
    deep_block.push_str(&"  ".repeat(2000));
    deep_block.push_str("leaf\n");
    let err = parse_yaml_str("deep.yaml", &deep_block).unwrap_err();
    assert_eq!(err.exit_code, ExitCode::InputOrUsage);
    assert_eq!(err.code, "YAML_DEPTH_LIMIT");
    assert_eq!(err.spans[0].line, MAX_NESTING_DEPTH + 1);
}

#[test]
fn lossless_float_parsing_preserves_exact_ieee754_bits() {
    let yaml = concat!(
        "pinf: .inf\n",
        "pinf_plus: +.INF\n",
        "ninf: -.Inf\n",
        "nan: .NaN\n",
        "neg_zero: -0.0\n",
        "pos_zero: 0.0\n",
        "sci: 1.5e-10\n",
        "dot_lead: -.5\n",
        "dot_trail: 1.e2\n",
        "prec_a: 0.3\n",
        "prec_b: 0.30000000000000004\n",
        "eps: 1.0000000000000002\n",
        "subnorm: 5e-324\n",
        "max: 1.7976931348623157e308\n",
        "over: 1e400\n",
        "nover: -1e400\n",
        "under_neg: -1e-400\n",
    );
    let docs = parse_yaml_str("floats.yaml", yaml).expect("valid floats");
    let root = docs[0].root.as_ref().unwrap();
    let bits = |k| match map_get(root, k).1.value {
        CV::Float(f) => f.to_bits(),
        ref other => panic!("expected Float for {k}, got {other:?}"),
    };
    assert_eq!(bits("pinf"), f64::INFINITY.to_bits());
    assert_eq!(bits("pinf_plus"), f64::INFINITY.to_bits());
    assert_eq!(bits("ninf"), f64::NEG_INFINITY.to_bits());
    assert!(CanonicalFloat::from_bits(bits("nan")).to_f64().is_nan());
    assert_eq!(bits("neg_zero"), (-0.0_f64).to_bits());
    assert_eq!(bits("pos_zero"), (0.0_f64).to_bits());
    assert_ne!(bits("neg_zero"), bits("pos_zero"));
    assert_eq!(bits("sci"), 1.5e-10_f64.to_bits());
    assert_eq!(bits("dot_lead"), (-0.5_f64).to_bits());
    assert_eq!(bits("dot_trail"), 100.0_f64.to_bits());
    assert_eq!(bits("prec_a"), 0.3_f64.to_bits());
    assert_eq!(bits("prec_b"), (0.1_f64 + 0.2_f64).to_bits());
    assert_ne!(bits("prec_a"), bits("prec_b"));
    assert_eq!(bits("eps"), (1.0_f64 + f64::EPSILON).to_bits());
    assert_eq!(bits("subnorm"), 1_u64);
    assert_eq!(bits("max"), f64::MAX.to_bits());
    assert_eq!(bits("over"), f64::INFINITY.to_bits());
    assert_eq!(bits("nover"), f64::NEG_INFINITY.to_bits());
    assert_eq!(bits("under_neg"), (-0.0_f64).to_bits());

    // -0.0 and 0.0 remain distinct map keys
    let key_yaml = "-0.0: neg\n0.0: pos\n";
    let kdocs = parse_yaml_str("fkeys.yaml", key_yaml).expect("distinct float keys");
    let CV::Map(m) = &kdocs[0].root.as_ref().unwrap().value else {
        panic!("expected Map");
    };
    assert_eq!(m.len(), 2);
}

#[test]
fn malformed_yaml_exact_spans_including_eof_and_multibyte_utf8() {
    // Mid-file syntax error after multi-byte UTF-8 and reserved directive
    let s1 = "%FOO café →\n---\nclé: @bad\n";
    let e1 = parse_yaml_str("bad1.yaml", s1).unwrap_err();
    assert_eq!(e1.exit_code, ExitCode::InputOrUsage);
    assert_eq!(e1.spans[0].file, "bad1.yaml");
    assert_eq!(e1.spans[0].doc_index, 0);
    assert_slice(s1, &e1.spans[0], "@", 3, 3);

    // EOF without trailing newline must report line 1 (NOT bogus line 2)
    let s2 = "a: [1, 2";
    let e2 = parse_yaml_str("eof1.yaml", s2).unwrap_err();
    assert_eq!(e2.exit_code, ExitCode::InputOrUsage);
    assert_eq!(e2.spans[0].byte_start, s2.len());
    assert_eq!(e2.spans[0].byte_end, s2.len());
    assert_eq!(e2.spans[0].line, 1);
    assert_eq!(e2.spans[0].end_line, 1);

    // EOF with trailing newline reports line 2
    let s3 = "a: [1, 2\n";
    let e3 = parse_yaml_str("eof2.yaml", s3).unwrap_err();
    assert_eq!(e3.exit_code, ExitCode::InputOrUsage);
    assert_eq!(e3.spans[0].byte_start, s3.len());
    assert_eq!(e3.spans[0].byte_end, s3.len());
    assert_eq!(e3.spans[0].line, 2);
    assert_eq!(e3.spans[0].end_line, 2);

    // Multi-byte UTF-8 before EOF error
    let s4 = "# café →\na: [1";
    let e4 = parse_yaml_str("eof_utf8.yaml", s4).unwrap_err();
    assert_eq!(e4.spans[0].byte_start, s4.len());
    assert_eq!(e4.spans[0].byte_end, s4.len());
    assert_eq!(e4.spans[0].line, 2);
    assert_eq!(e4.spans[0].end_line, 2);

    // Unterminated quoted scalar points to opening quote
    let s5 = "# café\nkey: \"unterminated\n";
    let e5 = parse_yaml_str("quote.yaml", s5).unwrap_err();
    assert_slice(s5, &e5.spans[0], "\"", 2, 2);

    // Mid-document BOM (3-byte UTF-8 char) reports exact 3-byte span
    let s6 = "a: \u{FEFF}b\n";
    let e6 = parse_yaml_str("mid_bom.yaml", s6).unwrap_err();
    assert_slice(s6, &e6.spans[0], "\u{FEFF}", 1, 1);
    assert_eq!(e6.spans[0].byte_start, 3);
    assert_eq!(e6.spans[0].byte_end, 6);
}

#[test]
fn load_dir_walks_deterministically_in_sorted_order_and_ignores_non_yaml() {
    let dir = TempDir::new("walk");
    dir.write("z.yaml", b"k: z\n");
    dir.write("a.yml", b"k: a0\n---\nk: a1\n");
    dir.write("sub/b.yaml", b"k: b\n");
    dir.write("sub/deep/c.yml", b"k: c\n");
    dir.write("dir.yaml/nested.yaml", b"k: nested\n");
    dir.write("README.md", b"not: [valid: yaml\n");
    dir.write("notes.txt", b"\xff\xfe binary non-yaml ignored");
    fs::create_dir_all(dir.path().join("empty_subdir")).unwrap();

    let docs = load_dir(dir.path()).expect("load valid directory");
    let got: Vec<(&str, usize)> = docs
        .iter()
        .map(|d| (d.file.as_str(), d.doc_index))
        .collect();
    assert_eq!(
        got,
        vec![
            ("a.yml", 0),
            ("a.yml", 1),
            ("dir.yaml/nested.yaml", 0),
            ("sub/b.yaml", 0),
            ("sub/deep/c.yml", 0),
            ("z.yaml", 0),
        ]
    );
}

#[cfg(unix)]
#[test]
fn load_dir_rejects_all_symlink_variants_fail_closed() {
    use std::os::unix::fs::symlink;

    let outside = TempDir::new("outside");
    let outside_file = outside.write("secret.yaml", b"k: secret\n");

    // 1. File symlink pointing outside root
    let d1 = TempDir::new("sym-file");
    symlink(&outside_file, d1.path().join("link.yaml")).unwrap();
    let e1 = load_dir(d1.path()).unwrap_err();
    assert_eq!(e1.exit_code, ExitCode::InputOrUsage);
    assert_eq!(e1.code, "SYMLINK_REJECTED");
    assert!(e1.message.contains("link.yaml"), "msg={}", e1.message);

    // 2. Directory symlink pointing outside root
    let d2 = TempDir::new("sym-dir");
    symlink(outside.path(), d2.path().join("sub_link")).unwrap();
    let e2 = load_dir(d2.path()).unwrap_err();
    assert_eq!(e2.exit_code, ExitCode::InputOrUsage);
    assert_eq!(e2.code, "SYMLINK_REJECTED");
    assert!(e2.message.contains("sub_link"), "msg={}", e2.message);

    // 3. Broken symlink
    let d3 = TempDir::new("sym-broken");
    symlink(
        d3.path().join("does-not-exist.yaml"),
        d3.path().join("broken.yaml"),
    )
    .unwrap();
    let e3 = load_dir(d3.path()).unwrap_err();
    assert_eq!(e3.exit_code, ExitCode::InputOrUsage);
    assert_eq!(e3.code, "SYMLINK_REJECTED");
    assert!(e3.message.contains("broken.yaml"), "msg={}", e3.message);

    // 4. Loop symlinks (self-loop and parent-loop)
    let d4 = TempDir::new("sym-loop");
    symlink(".", d4.path().join("loop")).unwrap();
    let e4 = load_dir(d4.path()).unwrap_err();
    assert_eq!(e4.exit_code, ExitCode::InputOrUsage);
    assert_eq!(e4.code, "SYMLINK_REJECTED");
    assert!(e4.message.contains("loop"), "msg={}", e4.message);

    let d4b = TempDir::new("sym-parent-loop");
    fs::create_dir_all(d4b.path().join("sub")).unwrap();
    symlink("..", d4b.path().join("sub/back")).unwrap();
    let e4b = load_dir(d4b.path()).unwrap_err();
    assert_eq!(e4b.exit_code, ExitCode::InputOrUsage);
    assert_eq!(e4b.code, "SYMLINK_REJECTED");
    assert!(e4b.message.contains("sub/back"), "msg={}", e4b.message);

    // 5. Root path itself is a symlink (plain, trailing `/`, and trailing `/.`)
    let parent = TempDir::new("sym-root");
    let real = parent.path().join("real");
    fs::create_dir_all(&real).unwrap();
    let root_link = parent.path().join("root_link");
    symlink(&real, &root_link).unwrap();
    for candidate in [
        root_link.clone(),
        PathBuf::from(format!("{}/", root_link.display())),
        root_link.join("."),
    ] {
        let e = load_dir(&candidate).unwrap_err();
        assert_eq!(e.exit_code, ExitCode::InputOrUsage);
        assert_eq!(e.code, "SYMLINK_REJECTED");
        assert!(e.message.contains("root_link"), "msg={}", e.message);
    }

    // 6. Non-YAML symlink inside root is still rejected
    let d6 = TempDir::new("sym-nonyaml");
    symlink(&outside_file, d6.path().join("notes.txt")).unwrap();
    let e6 = load_dir(d6.path()).unwrap_err();
    assert_eq!(e6.exit_code, ExitCode::InputOrUsage);
    assert_eq!(e6.code, "SYMLINK_REJECTED");
    assert!(e6.message.contains("notes.txt"), "msg={}", e6.message);
}

#[test]
fn load_dir_rejects_missing_nondir_invalid_utf8_and_non_utf8_paths() {
    let dir = TempDir::new("fs-errs");

    // Missing directory
    let missing = dir.path().join("nope");
    let e_miss = load_dir(&missing).unwrap_err();
    assert_eq!(e_miss.exit_code, ExitCode::InputOrUsage);
    assert_eq!(e_miss.code, "INPUT_IO_ERROR");
    assert!(e_miss.message.contains("nope"));

    // Regular file passed as directory
    let f = dir.write("single.yaml", b"a: 1\n");
    let e_file = load_dir(&f).unwrap_err();
    assert_eq!(e_file.exit_code, ExitCode::InputOrUsage);
    assert_eq!(e_file.code, "INPUT_NOT_DIR");

    // Invalid UTF-8 bytes inside YAML file (after standalone \r to verify exact line count)
    let bad_utf8_dir = TempDir::new("bad-utf8");
    bad_utf8_dir.write("bad.yaml", b"a: 1\rb: \xff\xfe\n");
    let e_utf8 = load_dir(bad_utf8_dir.path()).unwrap_err();
    assert_eq!(e_utf8.exit_code, ExitCode::InputOrUsage);
    assert_eq!(e_utf8.code, "INVALID_UTF8");
    assert_eq!(e_utf8.spans[0].file, "bad.yaml");
    assert_eq!(e_utf8.spans[0].line, 2);
    assert_eq!(e_utf8.spans[0].byte_start, 8);
    assert_eq!(e_utf8.spans[0].byte_end, 9);

    // Non-UTF-8 root path (works on macOS and Linux without panicking)
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let bad_root = PathBuf::from(OsString::from_vec(vec![b'/', b't', b'm', b'p', b'/', 0xff]));
        let e_root = load_dir(&bad_root).unwrap_err();
        assert_eq!(e_root.exit_code, ExitCode::InputOrUsage);
        assert_eq!(e_root.code, "NON_UTF8_PATH");
    }

    // Real on-disk non-UTF-8 entry name on Linux (macOS APFS rejects invalid UTF-8 filenames)
    #[cfg(target_os = "linux")]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let d_raw = TempDir::new("non-utf8-entry");
        let bad_name = OsString::from_vec(b"bad_\xff.yaml".to_vec());
        fs::write(d_raw.path().join(&bad_name), b"a: 1\n").expect("create non-utf8 file on Linux");
        let e = load_dir(d_raw.path()).unwrap_err();
        assert_eq!(e.exit_code, ExitCode::InputOrUsage);
        assert_eq!(e.code, "NON_UTF8_PATH");
    }
}

#[cfg(unix)]
#[test]
fn load_dir_rejects_unreadable_file_and_dir_and_fifo() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    // Unreadable file (skip permission assertion only if running as root uid 0)
    let is_root = Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .is_some_and(|s| s.trim() == "0");

    if !is_root {
        let d1 = TempDir::new("unreadable-file");
        let p = d1.write("secret.yaml", b"a: 1\n");
        fs::set_permissions(&p, fs::Permissions::from_mode(0o000)).unwrap();
        let e1 = load_dir(d1.path()).unwrap_err();
        assert_eq!(e1.exit_code, ExitCode::InputOrUsage);
        assert_eq!(e1.code, "INPUT_IO_ERROR");
        assert!(e1.message.contains("secret.yaml"));

        let d2 = TempDir::new("unreadable-dir");
        let sub = d2.path().join("locked");
        fs::create_dir_all(&sub).unwrap();
        fs::set_permissions(&sub, fs::Permissions::from_mode(0o000)).unwrap();
        let e2 = load_dir(d2.path()).unwrap_err();
        assert_eq!(e2.exit_code, ExitCode::InputOrUsage);
        assert_eq!(e2.code, "INPUT_IO_ERROR");
        assert!(e2.message.contains("locked"));
    }

    // Special file (FIFO) must fail closed without hanging
    let d3 = TempDir::new("fifo");
    let fifo = d3.path().join("pipe.yaml");
    let status = Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo");
    assert!(status.success(), "mkfifo failed");
    let e3 = load_dir(d3.path()).unwrap_err();
    assert_eq!(e3.exit_code, ExitCode::InputOrUsage);
    assert_eq!(e3.code, "UNSUPPORTED_FILE_TYPE");
    assert!(e3.message.contains("pipe.yaml"));
}
