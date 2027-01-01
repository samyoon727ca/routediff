use std::cmp::Ordering;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{Hash, Hasher};

use saphyr_parser::{Event, Parser};

use super::*;

fn hash_of<T: Hash>(value: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn span(
    file: &str,
    doc_index: usize,
    byte_start: usize,
    byte_end: usize,
    line: usize,
    end_line: usize,
) -> Span {
    Span {
        file: file.to_string(),
        doc_index,
        byte_start,
        byte_end,
        line,
        end_line,
    }
}

#[test]
fn exit_code_values_and_precedence() {
    assert_eq!(ExitCode::Equivalent.code(), 0);
    assert_eq!(ExitCode::Diverged.code(), 1);
    assert_eq!(ExitCode::Incomplete.code(), 2);
    assert_eq!(ExitCode::ModelBug.code(), 3);
    assert_eq!(ExitCode::InputOrUsage.code(), 64);

    // CHARTER.md I9 precedence: 64 > 3 > 1 > 2 > 0
    let ordered = [
        ExitCode::Equivalent,
        ExitCode::Incomplete,
        ExitCode::Diverged,
        ExitCode::ModelBug,
        ExitCode::InputOrUsage,
    ];
    for (i, &low) in ordered.iter().enumerate() {
        for &high in &ordered[i..] {
            assert_eq!(low.combine(high), high);
            assert_eq!(high.combine(low), high);
        }
    }
}

#[test]
fn span_display_and_yaml_span_utf8_byte_offsets() {
    let single = span("api.yaml", 0, 10, 24, 9, 9);
    assert_eq!(single.to_string(), "api.yaml:9");

    let multi = span("routes/shop.yaml", 2, 100, 250, 14, 21);
    assert_eq!(multi.to_string(), "routes/shop.yaml:14-21");

    // Multi-byte UTF-8 comment before scalar so char index != byte offset
    let yaml = "# café → route\nkey: value\n";
    let mut found = None;
    for item in Parser::new_from_iter(yaml.chars()) {
        let (ev, raw_span) = item.expect("valid YAML");
        if let Event::Scalar(val, _, _, _) = ev {
            if val == "value" {
                found = Some(Span::from_yaml("utf8.yaml", 0, yaml, raw_span));
            }
        }
    }
    let s = found.expect("scalar `value` must be parsed");
    assert_eq!(s.line, 2);
    assert_eq!(s.end_line, 2);
    assert_eq!(&yaml[s.byte_start..s.byte_end], "value");
}

#[test]
fn yaml_span_preserves_offsets_after_non_ascii_reserved_directive() {
    // Use `Parser::new_from_iter(src.chars())` (character-iterator input) rather than
    // `Parser::new_from_str`, because `saphyr_parser`'s `StrInput` returns byte lengths
    // for reserved-directive parameters while its scanner adds them to character indexes.
    for yaml in [
        "%FOO café\n---\nkey: value\n",
        "%CAFÉ café → route\n---\nkey: value\n",
    ] {
        let mut key_span = None;
        let mut val_span = None;
        for item in Parser::new_from_iter(yaml.chars()) {
            let (ev, raw_span) = item.expect("valid YAML");
            if let Event::Scalar(val, _, _, _) = ev {
                if val == "key" {
                    key_span = Some(Span::from_yaml("directive.yaml", 0, yaml, raw_span));
                } else if val == "value" {
                    val_span = Some(Span::from_yaml("directive.yaml", 0, yaml, raw_span));
                }
            }
        }
        let k = key_span.expect("scalar `key` must be parsed");
        assert_eq!(k.line, 3);
        assert_eq!(k.end_line, 3);
        assert_eq!(&yaml[k.byte_start..k.byte_end], "key");

        let v = val_span.expect("scalar `value` must be parsed");
        assert_eq!(v.line, 3);
        assert_eq!(v.end_line, 3);
        assert_eq!(&yaml[v.byte_start..v.byte_end], "value");
    }
}

#[test]
fn resource_identity_and_gateway_ref() {
    let ingress = ResourceId {
        api_version: "networking.k8s.io/v1".to_string(),
        kind: "Ingress".to_string(),
        namespace: Some("prod".to_string()),
        name: "api".to_string(),
    };
    assert_eq!(
        ingress.to_string(),
        "Ingress prod/api (networking.k8s.io/v1)"
    );

    let ic = ResourceId {
        api_version: "networking.k8s.io/v1".to_string(),
        kind: "IngressClass".to_string(),
        namespace: None,
        name: "nginx".to_string(),
    };
    assert_eq!(ic.to_string(), "IngressClass nginx (networking.k8s.io/v1)");

    let gw = GatewayRef::parse("infra/main-gw").expect("valid gateway ref");
    assert_eq!(gw.namespace, "infra");
    assert_eq!(gw.name, "main-gw");

    let gw_subdomain = GatewayRef::parse("prod-1/edge.main-gw").expect("valid DNS subdomain name");
    assert_eq!(gw_subdomain.namespace, "prod-1");
    assert_eq!(gw_subdomain.name, "edge.main-gw");

    let label63 = "a".repeat(63);
    let label64 = "a".repeat(64);
    let single253 = "a".repeat(253);
    let single254 = "a".repeat(254);
    let max_sub = format!("{label63}.{label63}.{label63}.{}", "b".repeat(61));
    assert_eq!(max_sub.len(), 253);
    assert!(GatewayRef::parse(&format!("{label63}/{max_sub}")).is_ok());

    let gw64 = GatewayRef::parse(&format!("infra/{label64}"))
        .expect("64-char single-segment Gateway name is a valid Kubernetes DNS subdomain");
    assert_eq!(gw64.namespace, "infra");
    assert_eq!(gw64.name, label64);

    let gw253 = GatewayRef::parse(&format!("infra/{single253}"))
        .expect("253-char single-segment Gateway name is a valid Kubernetes DNS subdomain");
    assert_eq!(gw253.namespace, "infra");
    assert_eq!(gw253.name, single253);

    let too_long_sub = format!("{max_sub}c");
    assert_eq!(too_long_sub.len(), 254);

    let bad_refs = [
        "".to_string(),
        "main".to_string(),
        "/main".to_string(),
        "infra/".to_string(),
        "a/b/c".to_string(),
        "a /b".to_string(),
        "a/b\n".to_string(),
        "--gateway=infra/main".to_string(),
        "-infra/main".to_string(),
        "infra-/main".to_string(),
        "infra/-main".to_string(),
        "infra/main-".to_string(),
        "infra.ns/main".to_string(),
        "Infra/main".to_string(),
        "infra/Main".to_string(),
        "infra/a..b".to_string(),
        "infra/a-.b".to_string(),
        "infra/a.-b".to_string(),
        "infra/.main".to_string(),
        "infra/main.".to_string(),
        "infra=1/main".to_string(),
        "infra/main=1".to_string(),
        "infra_1/main".to_string(),
        format!("{label64}/main"),
        format!("infra/{single254}"),
        format!("infra/{too_long_sub}"),
    ];
    for bad in &bad_refs {
        let diag = GatewayRef::parse(bad).expect_err(&format!("invalid gateway ref `{bad}`"));
        assert_eq!(diag.exit_code, ExitCode::InputOrUsage);
    }
}

#[test]
fn lossless_float_canonicalization_distinct_values_and_total_order() {
    let samples = [
        CanonicalFloat::from_bits(0xfff8_0000_0000_0002), // -qNaN payload 2
        CanonicalFloat::from_bits(0xfff8_0000_0000_0001), // -qNaN payload 1
        CanonicalFloat::from_bits(0xfff8_0000_0000_0000), // -qNaN payload 0
        CanonicalFloat::from_bits(0xfff0_0000_0000_0001), // -sNaN
        CanonicalFloat::from_f64(f64::NEG_INFINITY),
        CanonicalFloat::from_f64(f64::MIN),
        CanonicalFloat::from_f64(-1.0),
        CanonicalFloat::from_bits(0x8000_0000_0000_0001), // -min subnormal
        CanonicalFloat::from_f64(-0.0),
        CanonicalFloat::from_f64(0.0),
        CanonicalFloat::from_bits(0x0000_0000_0000_0001), // +min subnormal
        CanonicalFloat::from_f64(f64::MIN_POSITIVE),
        CanonicalFloat::from_f64(0.3),
        CanonicalFloat::from_f64(0.1 + 0.2), // 0.30000000000000004
        CanonicalFloat::from_f64(1.0),
        CanonicalFloat::from_f64(1.0 + f64::EPSILON),
        CanonicalFloat::from_f64(f64::MAX),
        CanonicalFloat::from_f64(f64::INFINITY),
        CanonicalFloat::from_bits(0x7ff0_0000_0000_0001), // +sNaN
        CanonicalFloat::from_bits(0x7ff8_0000_0000_0000), // +qNaN payload 0
        CanonicalFloat::from_bits(0x7ff8_0000_0000_0001), // +qNaN payload 1
        CanonicalFloat::from_bits(0x7ff8_0000_0000_0002), // +qNaN payload 2
    ];

    let mut seen_json = BTreeSet::new();
    for (i, &a) in samples.iter().enumerate() {
        assert_eq!(a, a, "reflexivity failed for {a:?}");
        assert_eq!(a.cmp(&a), Ordering::Equal);
        assert_eq!(hash_of(&a), hash_of(&a));

        let json = serde_json::to_string(&a).expect("serialize CanonicalFloat");
        assert!(
            seen_json.insert(json.clone()),
            "distinct floats collided in JSON: {json}"
        );
        let roundtrip: CanonicalFloat =
            serde_json::from_str(&json).expect("deserialize CanonicalFloat");
        assert_eq!(roundtrip.to_bits(), a.to_bits());
        assert_eq!(roundtrip, a);

        for &b in &samples[i + 1..] {
            assert_ne!(a, b, "distinct floats must not collide: {a:?} vs {b:?}");
            assert_eq!(a.cmp(&b), Ordering::Less, "expected {a:?} < {b:?}");
            assert_eq!(b.cmp(&a), Ordering::Greater, "expected {b:?} > {a:?}");
        }
    }

    let neg_zero = CanonicalFloat::from_f64(-0.0);
    let pos_zero = CanonicalFloat::from_f64(0.0);
    assert_ne!(neg_zero, pos_zero);
    assert_eq!(neg_zero.to_string(), "-0.0");
    assert_eq!(pos_zero.to_string(), "0.0");
    assert_ne!(hash_of(&neg_zero), hash_of(&pos_zero));
}

#[test]
fn canonical_float_rejects_malformed_wire_json() {
    for bad in [
        r#""0000000000000000:0.0""#,
        r#""0x000000000000000:0.0""#,
        r#""0x7FF0000000000000:inf""#,
        r#""0x0000000000000000:-0.0""#,
        r#""0x8000000000000000:0.0""#,
        r#""0x0000000000000000""#,
    ] {
        assert!(
            serde_json::from_str::<CanonicalFloat>(bad).is_err(),
            "expected error for malformed CanonicalFloat JSON: {bad}"
        );
    }
}

#[test]
fn canonical_value_deterministic_serialization_and_non_string_map_keys() {
    let c = |value| Node { value, span: None };
    let mut map_a = BTreeMap::new();
    map_a.insert(
        c(CanonicalValue::String("z".into())),
        c(CanonicalValue::Int(1)),
    );
    map_a.insert(
        c(CanonicalValue::Int(1)),
        c(CanonicalValue::String("one".into())),
    );
    map_a.insert(
        c(CanonicalValue::Float(CanonicalFloat::from_f64(-0.0))),
        c(CanonicalValue::String("neg-zero".into())),
    );
    map_a.insert(
        c(CanonicalValue::Float(CanonicalFloat::from_f64(0.0))),
        c(CanonicalValue::String("pos-zero".into())),
    );
    map_a.insert(
        c(CanonicalValue::Float(CanonicalFloat::from_f64(f64::NAN))),
        c(CanonicalValue::String("nan".into())),
    );
    map_a.insert(
        c(CanonicalValue::Null),
        c(CanonicalValue::String("null".into())),
    );
    map_a.insert(
        c(CanonicalValue::Bool(true)),
        c(CanonicalValue::Int(i128::MAX)),
    );
    map_a.insert(
        c(CanonicalValue::Bool(false)),
        c(CanonicalValue::Int(i128::MIN)),
    );

    assert_eq!(map_a.len(), 8);

    let node = c(CanonicalValue::Map(map_a));
    let json = node.to_canonical_json().expect("serialize Node");

    // Rebuilding the same map in reverse insertion order yields byte-identical JSON and SHA-256
    let mut map_b = BTreeMap::new();
    map_b.insert(
        c(CanonicalValue::Bool(false)),
        c(CanonicalValue::Int(i128::MIN)),
    );
    map_b.insert(
        c(CanonicalValue::Bool(true)),
        c(CanonicalValue::Int(i128::MAX)),
    );
    map_b.insert(
        c(CanonicalValue::Null),
        c(CanonicalValue::String("null".into())),
    );
    map_b.insert(
        c(CanonicalValue::Float(CanonicalFloat::from_f64(f64::NAN))),
        c(CanonicalValue::String("nan".into())),
    );
    map_b.insert(
        c(CanonicalValue::Float(CanonicalFloat::from_f64(0.0))),
        c(CanonicalValue::String("pos-zero".into())),
    );
    map_b.insert(
        c(CanonicalValue::Float(CanonicalFloat::from_f64(-0.0))),
        c(CanonicalValue::String("neg-zero".into())),
    );
    map_b.insert(
        c(CanonicalValue::Int(1)),
        c(CanonicalValue::String("one".into())),
    );
    map_b.insert(
        c(CanonicalValue::String("z".into())),
        c(CanonicalValue::Int(1)),
    );
    let node_b = c(CanonicalValue::Map(map_b));
    let json_b = node_b.to_canonical_json().expect("serialize Node B");
    assert_eq!(node_b, node);
    assert_eq!(json_b, json);
    assert_eq!(sha256_hex(json.as_bytes()), sha256_hex(json_b.as_bytes()));
}

#[test]
fn provenance_spans_separated_from_canonical_identity() {
    let sp = |value, s| Node {
        value,
        span: Some(s),
    };
    let span_a = span("a.yaml", 0, 0, 40, 1, 5);
    let span_b = span("z/copy.yaml", 3, 200, 260, 40, 46);

    let mut map_a = BTreeMap::new();
    map_a.insert(
        sp(
            CanonicalValue::String("b".into()),
            span("a.yaml", 0, 2, 5, 2, 2),
        ),
        sp(
            CanonicalValue::Float(CanonicalFloat::from_f64(-0.0)),
            span("a.yaml", 0, 7, 11, 2, 2),
        ),
    );
    map_a.insert(
        sp(
            CanonicalValue::String("a".into()),
            span("a.yaml", 0, 12, 15, 3, 3),
        ),
        sp(CanonicalValue::Int(42), span("a.yaml", 0, 17, 19, 3, 3)),
    );
    let node_a = sp(CanonicalValue::Map(map_a), span_a);

    // Reversed insertion order and completely different spans
    let mut map_b = BTreeMap::new();
    map_b.insert(
        sp(
            CanonicalValue::String("a".into()),
            span("z/copy.yaml", 3, 205, 208, 41, 41),
        ),
        sp(
            CanonicalValue::Int(42),
            span("z/copy.yaml", 3, 210, 212, 41, 41),
        ),
    );
    map_b.insert(
        sp(
            CanonicalValue::String("b".into()),
            span("z/copy.yaml", 3, 215, 218, 42, 42),
        ),
        sp(
            CanonicalValue::Float(CanonicalFloat::from_f64(-0.0)),
            span("z/copy.yaml", 3, 220, 224, 42, 42),
        ),
    );
    let node_b = sp(CanonicalValue::Map(map_b), span_b.clone());

    assert_ne!(node_a.span, node_b.span);
    assert_eq!(node_a, node_b);
    assert_eq!(node_a.cmp(&node_b), Ordering::Equal);
    assert_eq!(hash_of(&node_a), hash_of(&node_b));
    let json_a = serde_json::to_string(&node_a).unwrap();
    let json_b = serde_json::to_string(&node_b).unwrap();
    assert_eq!(json_a, json_b);
    assert_eq!(sha256_hex(json_a.as_bytes()), sha256_hex(json_b.as_bytes()));

    // Changing -0.0 to +0.0 changes canonical identity
    let mut map_c = BTreeMap::new();
    map_c.insert(
        sp(
            CanonicalValue::String("a".into()),
            span("z/copy.yaml", 3, 205, 208, 41, 41),
        ),
        sp(
            CanonicalValue::Int(42),
            span("z/copy.yaml", 3, 210, 212, 41, 41),
        ),
    );
    map_c.insert(
        sp(
            CanonicalValue::String("b".into()),
            span("z/copy.yaml", 3, 215, 218, 42, 42),
        ),
        sp(
            CanonicalValue::Float(CanonicalFloat::from_f64(0.0)),
            span("z/copy.yaml", 3, 220, 224, 42, 42),
        ),
    );
    let node_c = sp(CanonicalValue::Map(map_c), span_b);
    assert_ne!(node_a, node_c);
    assert_eq!(node_a.cmp(&node_c), Ordering::Less);
}

#[test]
fn diagnostic_formatting_sorts_spans_and_roundtrips_json() {
    let s1 = span("b.yaml", 1, 50, 80, 10, 14);
    let s2 = span("a.yaml", 0, 0, 20, 1, 1);
    let diag = Diagnostic::input_error(
        "DUPLICATE_CONFLICT",
        "conflicting duplicate Ingress default/web",
        vec![s1.clone(), s2.clone(), s1.clone()],
    );

    assert_eq!(diag.spans, vec![s2, s1]);
    assert_eq!(diag.exit_code, ExitCode::InputOrUsage);

    let formatted = diag.to_string();
    assert_eq!(
        formatted,
        "error[DUPLICATE_CONFLICT] (exit 64): conflicting duplicate Ingress default/web\n  at a.yaml:1 (doc 0, bytes 0..20)\n  at b.yaml:10-14 (doc 1, bytes 50..80)"
    );

    let json = serde_json::to_string(&diag).expect("serialize Diagnostic");
    let decoded: Diagnostic = serde_json::from_str(&json).expect("deserialize Diagnostic");
    assert_eq!(decoded, diag);
}

#[test]
fn sha256_hex_known_vectors() {
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}
