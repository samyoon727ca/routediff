use routediff::model::{CanonicalValue, InputDiagnostic, Provenance, ResourceId, SourceSpan};
use routediff::yaml::{load_dir, load_yaml_str};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "routediff-yaml-test-{}-{}-{id}",
            std::process::id(),
            tag
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn field<'a>(prov: &'a Provenance, key: &str) -> (&'a SourceSpan, &'a Provenance) {
    let Provenance::Map(_, map) = prov else {
        panic!("expected Map provenance, got {prov:?}");
    };
    let (ks, vp) = map
        .get(key)
        .unwrap_or_else(|| panic!("missing key `{key}`"));
    (ks, vp)
}

fn seq_item(prov: &Provenance, idx: usize) -> &Provenance {
    let Provenance::Seq(_, items) = prov else {
        panic!("expected Seq provenance, got {prov:?}");
    };
    &items[idx]
}

fn slice<'a>(src: &'a str, sp: &SourceSpan) -> &'a str {
    &src[sp.byte_start..sp.byte_end]
}

#[test]
fn multi_doc_nested_spans_are_exact() {
    let content = "\
# leading comment
apiVersion: networking.k8s.io/v1
kind: Ingress
metadata:
  name: api
  annotations:
    nginx.ingress.kubernetes.io/rewrite-target: /$2
    nginx.ingress.kubernetes.io/use-regex: \"true\"
spec:
  rules:
    - host: api.test
      http:
        paths:
          - path: ^/api(.*)$
            pathType: ImplementationSpecific
            backend:
              service:
                name: orders-svc
                port:
                  number: 8080
---
apiVersion: v1
kind: Service
metadata:
  name: orders-svc
spec:
  ports: [8080, 443]
  selector: {app: orders, tier: \"web\"}
";

    let docs = load_yaml_str("api.yaml", content).unwrap();
    assert_eq!(docs.len(), 2);

    // Document 0 checks
    let d0 = &docs[0];
    let root0 = d0.provenance.span();
    assert_eq!(root0.file, "api.yaml");
    assert_eq!(root0.doc_index, 0);
    assert_eq!(root0.line, 2);
    assert_eq!(root0.end_line, 20);
    assert!(slice(content, root0).starts_with("apiVersion:"));
    assert!(slice(content, root0).ends_with("8080"));

    let (meta_ks, meta_p) = field(&d0.provenance, "metadata");
    assert_eq!(slice(content, meta_ks), "metadata");
    assert_eq!(meta_ks.line, 4);
    assert_eq!(meta_p.span().line, 5);
    assert_eq!(meta_p.span().end_line, 8);

    let (_, ann_p) = field(meta_p, "annotations");
    let (rw_ks, rw_vp) = field(ann_p, "nginx.ingress.kubernetes.io/rewrite-target");
    assert_eq!(rw_ks.file, "api.yaml");
    assert_eq!(rw_ks.doc_index, 0);
    assert_eq!(rw_ks.line, 7);
    assert_eq!(rw_ks.end_line, 7);
    assert_eq!(
        slice(content, rw_ks),
        "nginx.ingress.kubernetes.io/rewrite-target"
    );
    assert_eq!(slice(content, rw_vp.span()), "/$2");
    assert_eq!(rw_vp.span().line, 7);

    let (_, use_re_vp) = field(ann_p, "nginx.ingress.kubernetes.io/use-regex");
    assert_eq!(use_re_vp.span().line, 8);
    assert_eq!(slice(content, use_re_vp.span()), "\"true\"");
    // Quoted "true" remains CanonicalValue::String, not Bool
    if let CanonicalValue::Map(root) = &d0.canonical {
        if let CanonicalValue::Map(meta) = &root["metadata"] {
            if let CanonicalValue::Map(ann) = &meta["annotations"] {
                assert_eq!(
                    ann["nginx.ingress.kubernetes.io/use-regex"],
                    CanonicalValue::String("true".into())
                );
            } else {
                panic!("expected annotations map");
            }
        }
    }

    // Nested sequence & map inside spec.rules[0].http.paths[0].backend.service.port.number
    let (_, spec_p) = field(&d0.provenance, "spec");
    let (_, rules_p) = field(spec_p, "rules");
    assert_eq!(rules_p.span().line, 11);
    assert_eq!(rules_p.span().end_line, 20);
    let rule0 = seq_item(rules_p, 0);
    let (_, http_p) = field(rule0, "http");
    let (_, paths_p) = field(http_p, "paths");
    let path0 = seq_item(paths_p, 0);
    let (path_ks, path_vp) = field(path0, "path");
    assert_eq!(path_ks.line, 14);
    assert_eq!(slice(content, path_vp.span()), "^/api(.*)$");
    let (_, backend_p) = field(path0, "backend");
    let (_, svc_p) = field(backend_p, "service");
    let (_, port_p) = field(svc_p, "port");
    let (_, num_vp) = field(port_p, "number");
    assert_eq!(num_vp.span().line, 20);
    assert_eq!(num_vp.span().end_line, 20);
    assert_eq!(slice(content, num_vp.span()), "8080");

    // Document 1 checks (flow sequence and flow mapping)
    let d1 = &docs[1];
    assert_eq!(d1.provenance.span().doc_index, 1);
    assert_eq!(d1.provenance.span().line, 22);
    assert_eq!(d1.provenance.span().end_line, 28);
    let (_, spec1_p) = field(&d1.provenance, "spec");
    let (_, ports_p) = field(spec1_p, "ports");
    assert_eq!(ports_p.span().doc_index, 1);
    assert_eq!(ports_p.span().line, 27);
    assert_eq!(slice(content, ports_p.span()), "[8080, 443]");
    assert_eq!(slice(content, seq_item(ports_p, 1).span()), "443");

    let (_, sel_p) = field(spec1_p, "selector");
    assert_eq!(sel_p.span().line, 28);
    assert_eq!(slice(content, sel_p.span()), "{app: orders, tier: \"web\"}");
    let (tier_ks, tier_vp) = field(sel_p, "tier");
    assert_eq!(slice(content, tier_ks), "tier");
    assert_eq!(slice(content, tier_vp.span()), "\"web\"");
}

#[test]
fn multibyte_utf8_and_crlf_preserve_exact_byte_offsets() {
    let content =
        "# arrow → café 🚀\r\nkind: Ingress\r\nmetadata:\r\n  name: résumé\r\n  port: 80\r\n";
    let docs = load_yaml_str("utf8.yaml", content).unwrap();
    assert_eq!(docs.len(), 1);
    let (kind_ks, kind_vp) = field(&docs[0].provenance, "kind");
    assert_eq!(kind_ks.line, 2);
    assert_eq!(slice(content, kind_ks), "kind");
    assert_eq!(slice(content, kind_vp.span()), "Ingress");

    let (_, meta_p) = field(&docs[0].provenance, "metadata");
    let (_, name_vp) = field(meta_p, "name");
    assert_eq!(name_vp.span().line, 4);
    assert_eq!(name_vp.span().end_line, 4);
    assert_eq!(slice(content, name_vp.span()), "résumé");

    let (_, port_vp) = field(meta_p, "port");
    assert_eq!(port_vp.span().line, 5);
    assert_eq!(slice(content, port_vp.span()), "80");
}

#[test]
fn provenance_is_separate_from_canonical_identity_and_deterministic_dir_walk() {
    let dir = TempDir::new("dir-walk");
    fs::create_dir_all(dir.0.join("sub/nested")).unwrap();
    fs::write(dir.0.join("README.md"), "not yaml").unwrap();
    fs::write(dir.0.join("expected.tsv"), "also ignored").unwrap();
    fs::write(
        dir.0.join("z.yaml"),
        "kind: Service\napiVersion: v1\nmetadata:\n  name: echo\n",
    )
    .unwrap();
    fs::write(
        dir.0.join("a.yml"),
        "# comment only before\napiVersion: v1\nkind: Service\nmetadata:\n  name: echo\n",
    )
    .unwrap();
    fs::write(
        dir.0.join("sub/nested/b.YML"),
        "apiVersion: v1\nkind: ConfigMap\n---\napiVersion: v1\nkind: Service\nmetadata:\n  name: echo\n",
    )
    .unwrap();

    let docs = load_dir(&dir.0).unwrap();
    assert_eq!(docs.len(), 4);

    // Deterministic sorted relative path order with `/` separators
    let locs: Vec<(&str, usize)> = docs
        .iter()
        .map(|d| {
            (
                d.provenance.span().file.as_str(),
                d.provenance.span().doc_index,
            )
        })
        .collect();
    assert_eq!(
        locs,
        vec![
            ("a.yml", 0),
            ("sub/nested/b.YML", 0),
            ("sub/nested/b.YML", 1),
            ("z.yaml", 0),
        ]
    );

    // Identical canonical content across different files, doc indices, comments, and key orders
    assert_eq!(docs[0].canonical, docs[2].canonical);
    assert_eq!(docs[0].canonical, docs[3].canonical);
    assert_eq!(
        docs[0].canonical.digest_sha256(),
        docs[3].canonical.digest_sha256()
    );
    assert_eq!(
        serde_json::to_string(&docs[0].canonical).unwrap(),
        serde_json::to_string(&docs[3].canonical).unwrap()
    );
    // Provenance remains distinct
    assert_ne!(docs[0].provenance, docs[3].provenance);
    assert_eq!(docs[0].provenance.span().file, "a.yml");
    assert_eq!(docs[2].provenance.span().doc_index, 1);
    assert_eq!(docs[3].provenance.span().file, "z.yaml");
}

#[test]
fn empty_file_and_empty_documents_handled_cleanly() {
    assert!(load_yaml_str("empty.yaml", "").unwrap().is_empty());
    assert!(load_yaml_str("comments.yaml", "# only comments\n")
        .unwrap()
        .is_empty());

    let docs = load_yaml_str("blank-doc.yaml", "---\n# blank doc 0\n---\nkind: Ingress\n").unwrap();
    assert_eq!(docs.len(), 2);
    assert_eq!(docs[0].canonical, CanonicalValue::Null);
    assert_eq!(docs[0].provenance.span().doc_index, 0);
    assert_eq!(docs[1].provenance.span().doc_index, 1);
    assert_eq!(docs[1].provenance.span().line, 4);
}

#[test]
fn malformed_yaml_reports_exact_doc_index_line_and_byte_span() {
    let bad = "\
apiVersion: v1
kind: Service
---
apiVersion: networking.k8s.io/v1
kind: [unclosed
";
    let err = load_yaml_str("broken.yaml", bad).unwrap_err();
    assert_eq!(err.code, "MALFORMED_YAML");
    assert_eq!(err.spans.len(), 1);
    let sp = &err.spans[0];
    assert_eq!(sp.file, "broken.yaml");
    assert_eq!(sp.doc_index, 1);
    assert!(sp.line >= 5);
    assert!(sp.byte_start >= bad.find("kind: [unclosed").unwrap());
    let rendered = err.to_string();
    assert!(rendered.contains("broken.yaml:"));
    assert!(rendered.contains("doc 1"));
}

#[test]
fn duplicate_keys_unresolved_alias_alias_bomb_and_deep_nesting_fail_closed() {
    // Duplicate key in doc 1
    let dup = "a: 1\n---\nport: 80\nport: 443\n";
    let err = load_yaml_str("dup.yaml", dup).unwrap_err();
    assert_eq!(err.code, "MALFORMED_YAML");
    assert_eq!(err.spans[0].file, "dup.yaml");
    assert_eq!(err.spans[0].doc_index, 1);
    assert_eq!(err.spans[0].line, 4);

    // Unresolved alias
    let bad_alias = "a: *missing\n";
    let err = load_yaml_str("alias.yaml", bad_alias).unwrap_err();
    assert_eq!(err.code, "MALFORMED_YAML");
    assert_eq!(err.spans[0].line, 1);

    // Billion-laughs alias bomb is stopped safely without OOM
    let bomb = "\
a: &a [x, x, x, x, x, x, x, x, x, x]
b: &b [*a, *a, *a, *a, *a, *a, *a, *a, *a, *a]
c: &c [*b, *b, *b, *b, *b, *b, *b, *b, *b, *b]
d: &d [*c, *c, *c, *c, *c, *c, *c, *c, *c, *c]
e: &e [*d, *d, *d, *d, *d, *d, *d, *d, *d, *d]
f: &f [*e, *e, *e, *e, *e, *e, *e, *e, *e, *e]
";
    let err = load_yaml_str("bomb.yaml", bomb).unwrap_err();
    assert_eq!(err.code, "MALFORMED_YAML");
    assert_eq!(err.spans[0].file, "bomb.yaml");

    // Deep nesting guard
    let deep = format!("{}{}", "[".repeat(160), "]".repeat(160));
    let err = load_yaml_str("deep.yaml", &deep).unwrap_err();
    assert_eq!(err.code, "UNSUPPORTED_YAML");
    assert_eq!(err.spans[0].file, "deep.yaml");

    // Non-scalar mapping key
    let complex_key = "? [a, b]\n: val\n";
    let err = load_yaml_str("complex.yaml", complex_key).unwrap_err();
    assert_eq!(err.code, "UNSUPPORTED_YAML");
    assert_eq!(err.spans[0].line, 1);

    // Colliding scalar keys after stringification (1 vs "1") return BOTH spans
    let collide = "1: first\n\"1\": second\n";
    let err = load_yaml_str("collide.yaml", collide).unwrap_err();
    assert_eq!(err.code, "DUPLICATE_KEY");
    assert_eq!(err.spans.len(), 2);
    assert_eq!(err.spans[0].line, 1);
    assert_eq!(err.spans[1].line, 2);
}

#[test]
fn scalars_block_styles_empty_containers_and_indentless_seq_spans() {
    let content = "\
empty_map: {}
empty_seq: []
plain_bool: true
plain_null: ~
yes_str: yes
int_val: 0x10
oct_val: 0o10
float_val: 1.5
indentless:
- first
- second
snippet: |
  line one
  line two
after: ok
";
    let docs = load_yaml_str("styles.yaml", content).unwrap();
    assert_eq!(docs.len(), 1);
    let d = &docs[0];

    let (_, em) = field(&d.provenance, "empty_map");
    assert_eq!(slice(content, em.span()), "{}");
    let (_, es) = field(&d.provenance, "empty_seq");
    assert_eq!(slice(content, es.span()), "[]");

    let (_, ind) = field(&d.provenance, "indentless");
    assert_eq!(ind.span().line, 10);
    assert_eq!(ind.span().end_line, 11);
    assert_eq!(slice(content, seq_item(ind, 0).span()), "first");
    assert_eq!(slice(content, seq_item(ind, 1).span()), "second");

    let (_, snip) = field(&d.provenance, "snippet");
    assert_eq!(snip.span().line, 12);
    assert_eq!(snip.span().end_line, 14);

    let (_, after) = field(&d.provenance, "after");
    assert_eq!(after.span().line, 15);
    assert_eq!(slice(content, after.span()), "ok");

    if let CanonicalValue::Map(m) = &d.canonical {
        assert_eq!(m["plain_bool"], CanonicalValue::Bool(true));
        assert_eq!(m["plain_null"], CanonicalValue::Null);
        assert_eq!(m["yes_str"], CanonicalValue::String("yes".into()));
        assert_eq!(m["int_val"], CanonicalValue::Int(16));
        assert_eq!(m["oct_val"], CanonicalValue::Int(8));
        assert_eq!(m["float_val"], CanonicalValue::String("1.5".into()));
        assert_eq!(
            m["snippet"],
            CanonicalValue::String("line one\nline two\n".into())
        );
    } else {
        panic!("expected Map");
    }
}

#[test]
fn unreadable_inputs_report_structured_diagnostics() {
    let dir = TempDir::new("unreadable");
    // Missing directory
    let err = load_dir(&dir.0.join("does-not-exist")).unwrap_err();
    assert_eq!(err.code, "UNREADABLE_INPUT");
    assert_eq!(err.spans.len(), 1);

    // File instead of directory
    let file_path = dir.0.join("single.yaml");
    fs::write(&file_path, "a: 1\n").unwrap();
    let err = load_dir(&file_path).unwrap_err();
    assert_eq!(err.code, "UNREADABLE_INPUT");

    // Invalid UTF-8 in YAML file
    let bad_utf8_dir = TempDir::new("bad-utf8");
    fs::write(bad_utf8_dir.0.join("bad.yaml"), [0xff, 0xfe, 0xfd]).unwrap();
    let err = load_dir(&bad_utf8_dir.0).unwrap_err();
    assert_eq!(err.code, "UNREADABLE_INPUT");
    assert_eq!(err.spans[0].file, "bad.yaml");

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let loop_dir = TempDir::new("symlink-loop");
        symlink(&loop_dir.0, loop_dir.0.join("self_loop")).unwrap();
        let err = load_dir(&loop_dir.0).unwrap_err();
        assert_eq!(err.code, "UNREADABLE_INPUT");
        assert_eq!(err.spans[0].file, "self_loop");

        let broken_dir = TempDir::new("broken-symlink");
        symlink(
            broken_dir.0.join("missing.yaml"),
            broken_dir.0.join("dangling.yaml"),
        )
        .unwrap();
        let err = load_dir(&broken_dir.0).unwrap_err();
        assert_eq!(err.code, "UNREADABLE_INPUT");
        assert_eq!(err.spans[0].file, "dangling.yaml");
    }
}

#[test]
fn model_display_formatting_covers_spans_resource_ids_and_diagnostics() {
    let namespaced = ResourceId {
        api_version: "networking.k8s.io/v1".into(),
        kind: "Ingress".into(),
        namespace: Some("shop".into()),
        name: "cart".into(),
    };
    assert_eq!(
        namespaced.to_string(),
        "networking.k8s.io/v1/Ingress shop/cart"
    );

    let cluster = ResourceId {
        api_version: "networking.k8s.io/v1".into(),
        kind: "IngressClass".into(),
        namespace: None,
        name: "nginx".into(),
    };
    assert_eq!(
        cluster.to_string(),
        "networking.k8s.io/v1/IngressClass nginx"
    );

    let s1 = SourceSpan {
        file: "a.yaml".into(),
        doc_index: 0,
        byte_start: 0,
        byte_end: 10,
        line: 3,
        end_line: 3,
    };
    let s2 = SourceSpan {
        file: "b.yaml".into(),
        doc_index: 2,
        byte_start: 15,
        byte_end: 40,
        line: 5,
        end_line: 8,
    };
    assert_eq!(s1.to_string(), "a.yaml:3 (doc 0, bytes 0..10)");
    assert_eq!(s2.to_string(), "b.yaml:5-8 (doc 2, bytes 15..40)");

    let diag = InputDiagnostic::new("CONFLICT", "conflicting object", vec![s1, s2]);
    let rendered = diag.to_string();
    assert!(rendered.contains("error[CONFLICT]: conflicting object"));
    assert!(rendered.contains("at a.yaml:3 (doc 0, bytes 0..10)"));
    assert!(rendered.contains("at b.yaml:5-8 (doc 2, bytes 15..40)"));
}
