use routediff::model::Span;
use saphyr_parser::{Event, Parser};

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
