//! YAML 1.2 Core Schema scalar, tag, integer, and lossless float resolution.

use std::borrow::Cow;

use saphyr_parser::{ScalarStyle, Tag};

use crate::model::{CanonicalFloat, CanonicalValue, Diagnostic, Span};

/// Deterministic positive quiet-NaN IEEE-754 bit pattern for `.nan` / `.NaN` / `.NAN`.
pub const CANONICAL_NAN_BITS: u64 = 0x7ff8_0000_0000_0000;

const CORE_SCHEMA_PREFIX: &str = "tag:yaml.org,2002:";
const MAX_PREVIEW_CHARS: usize = 64;

/// Returns the canonical concatenated tag URI (or local/non-specific tag) for `tag`.
pub fn canonical_tag_name(tag: &Tag) -> Cow<'_, str> {
    if tag.handle.is_empty() {
        Cow::Borrowed(&tag.suffix)
    } else if tag.suffix.is_empty() {
        Cow::Borrowed(&tag.handle)
    } else {
        Cow::Owned(format!("{}{}", tag.handle, tag.suffix))
    }
}

/// Returns `true` iff `raw` matches the YAML 1.2 Core Schema `!!null` grammar.
pub fn is_yaml_null(raw: &str) -> bool {
    matches!(raw, "" | "~" | "null" | "Null" | "NULL")
}

/// Parses `raw` per the YAML 1.2 Core Schema `!!bool` grammar.
pub fn parse_yaml_bool(raw: &str) -> Option<bool> {
    match raw {
        "true" | "True" | "TRUE" => Some(true),
        "false" | "False" | "FALSE" => Some(false),
        _ => None,
    }
}

/// Parses `raw` per the YAML 1.2 Core Schema `!!int` grammar (`[+-]?[0-9]+`, `0o[0-7]+`,
/// `0x[0-9a-fA-F]+`) into `i128`, failing closed with exit-64 on `i128` overflow.
pub fn parse_yaml_int(raw: &str, span: &Span) -> Result<Option<i128>, Diagnostic> {
    let (digits, radix, src) = if let Some(h) = raw.strip_prefix("0x") {
        (h, 16, h)
    } else if let Some(o) = raw.strip_prefix("0o") {
        (o, 8, o)
    } else {
        (raw.strip_prefix(['+', '-']).unwrap_or(raw), 10, raw)
    };
    let valid = !digits.is_empty()
        && digits.bytes().all(|b| match radix {
            16 => b.is_ascii_hexdigit(),
            8 => matches!(b, b'0'..=b'7'),
            _ => b.is_ascii_digit(),
        });
    if !valid {
        return Ok(None);
    }
    i128::from_str_radix(src, radix)
        .map(Some)
        .map_err(|_| int_overflow(raw, span))
}

/// Parses `raw` per the YAML 1.2 Core Schema `!!float` grammar into a lossless [`CanonicalFloat`],
/// preserving `-0.0` vs `0.0` and mapping all NaN spellings to [`CANONICAL_NAN_BITS`].
pub fn parse_yaml_float(raw: &str) -> Option<CanonicalFloat> {
    let v = match raw {
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" => f64::INFINITY,
        "-.inf" | "-.Inf" | "-.INF" => f64::NEG_INFINITY,
        ".nan" | ".NaN" | ".NAN" => return Some(CanonicalFloat::from_bits(CANONICAL_NAN_BITS)),
        _ if is_yaml_decimal_float(raw) => raw.parse::<f64>().ok()?,
        _ => return None,
    };
    Some(if v.is_nan() {
        CanonicalFloat::from_bits(CANONICAL_NAN_BITS)
    } else {
        CanonicalFloat::from_f64(v)
    })
}

/// Resolves an untagged plain scalar per the YAML 1.2 Core Schema.
pub fn resolve_plain_scalar(raw: &str, span: &Span) -> Result<CanonicalValue, Diagnostic> {
    if is_yaml_null(raw) {
        Ok(CanonicalValue::Null)
    } else if let Some(b) = parse_yaml_bool(raw) {
        Ok(CanonicalValue::Bool(b))
    } else if let Some(n) = parse_yaml_int(raw, span)? {
        Ok(CanonicalValue::Int(n))
    } else if let Some(f) = parse_yaml_float(raw) {
        Ok(CanonicalValue::Float(f))
    } else {
        Ok(CanonicalValue::String(raw.into()))
    }
}

/// Resolves any YAML scalar (plain, quoted, or block, with optional explicit tag) into a
/// [`CanonicalValue`], failing closed with exit-64 [`Diagnostic`]s on invalid tagged values,
/// `i128` overflows, or unknown/custom tags.
pub fn resolve_scalar(
    raw: &str,
    style: ScalarStyle,
    tag: Option<&Tag>,
    span: &Span,
) -> Result<CanonicalValue, Diagnostic> {
    let Some(tag) = tag else {
        return match style {
            ScalarStyle::Plain => resolve_plain_scalar(raw, span),
            _ => Ok(CanonicalValue::String(raw.into())),
        };
    };
    if tag.handle.is_empty() && tag.suffix == "!" {
        return Ok(CanonicalValue::String(raw.into()));
    }
    let full = canonical_tag_name(tag);
    let err = |t| invalid_tagged(t, raw, span);
    match full.strip_prefix(CORE_SCHEMA_PREFIX) {
        Some("str") => Ok(CanonicalValue::String(raw.into())),
        Some("null") if is_yaml_null(raw) => Ok(CanonicalValue::Null),
        Some("null") => Err(err("!!null")),
        Some("bool") => parse_yaml_bool(raw)
            .map(CanonicalValue::Bool)
            .ok_or_else(|| err("!!bool")),
        Some("int") => parse_yaml_int(raw, span)?
            .map(CanonicalValue::Int)
            .ok_or_else(|| err("!!int")),
        Some("float") => parse_yaml_float(raw)
            .map(CanonicalValue::Float)
            .ok_or_else(|| err("!!float")),
        _ => Err(Diagnostic::input_error(
            "YAML_UNKNOWN_TAG",
            format!("unsupported YAML scalar tag `{}`", preview(&full)),
            vec![span.clone()],
        )),
    }
}

fn is_yaml_decimal_float(raw: &str) -> bool {
    let b = raw.as_bytes();
    let eat = |i: &mut usize| {
        let s = *i;
        while matches!(b.get(*i), Some(b'0'..=b'9')) {
            *i += 1;
        }
        *i > s
    };
    let mut i = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let has_int = eat(&mut i);
    let has_frac = b.get(i) == Some(&b'.') && {
        i += 1;
        eat(&mut i)
    };
    if !has_int && !has_frac {
        return false;
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        i += 1 + usize::from(matches!(b.get(i + 1), Some(b'+' | b'-')));
        if !eat(&mut i) {
            return false;
        }
    }
    i == b.len()
}

fn preview(raw: &str) -> Cow<'_, str> {
    match raw.char_indices().nth(MAX_PREVIEW_CHARS) {
        Some((idx, _)) => Cow::Owned(format!("{}...", &raw[..idx])),
        None => Cow::Borrowed(raw),
    }
}

fn int_overflow(raw: &str, span: &Span) -> Diagnostic {
    let msg = format!("YAML integer `{}` overflows i128", preview(raw));
    Diagnostic::input_error("YAML_INT_OVERFLOW", msg, vec![span.clone()])
}

fn invalid_tagged(tag: &str, raw: &str, span: &Span) -> Diagnostic {
    let msg = format!("invalid {tag} scalar `{}`", preview(raw));
    Diagnostic::input_error("YAML_INVALID_TAGGED_SCALAR", msg, vec![span.clone()])
}
