//! Structural attachment descriptors from adapters.inbox_message_from_envelope.
//! Preserve the legacy whitelist as opaque borrowed values, not interpreted
//! content. No attachment retrieval, bytes, transcript enrichment or authority.
//! Numeric size is an exact signed decimal lexeme, never rounded into a value
//! or interpreted as a permission or resource bound.

use serde_json::Value;
use unicode_general_category::{get_general_category, GeneralCategory};

const FIELDS: [&str; 10] = [
    "kind",
    "content_type",
    "filename",
    "src",
    "attachment_id",
    "provider_ref",
    "transcript",
    "transcription_status",
    "transcription_model",
    "provider_media_id",
];

#[derive(Debug, PartialEq)]
pub(crate) struct Descriptor<'a> {
    pub idx: usize,
    pub fields: Vec<(&'static str, &'a Value)>,
    pub size_decimal: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DescriptorError {
    UnsupportedNumericSize,
}

/// Unicode decimal digit groups are consecutive ranges of ten. This is the
/// same Unicode category contract used by the legacy Python int parser.
fn decimal_digit(ch: char) -> Option<u8> {
    if get_general_category(ch) != GeneralCategory::DecimalNumber {
        return None;
    }
    let cp = ch as u32;
    let mut start = cp;
    while let Some(previous) = start.checked_sub(1).and_then(char::from_u32) {
        if get_general_category(previous) != GeneralCategory::DecimalNumber {
            break;
        }
        start -= 1;
    }
    Some(((cp - start) % 10) as u8)
}

fn parse_int_string(raw: &str) -> Option<String> {
    // Python int accepts Unicode decimal digits and one underscore between
    // digits, but rejects the additional U+001C..001F str.strip characters.
    let text = raw.trim();
    let (negative, rest) = if let Some(rest) = text.strip_prefix('-') {
        (true, rest)
    } else {
        (false, text.strip_prefix('+').unwrap_or(text))
    };
    let mut digits = String::new();
    let mut previous_digit = false;
    for ch in rest.chars() {
        if let Some(digit) = decimal_digit(ch) {
            // Legacy Python's ordinary default integer-string limit.
            if digits.len() == 4300 {
                return None;
            }
            digits.push(char::from(b'0' + digit));
            previous_digit = true;
        } else if ch == '_' && previous_digit {
            previous_digit = false;
        } else {
            return None;
        }
    }
    if digits.is_empty() || !previous_digit {
        return None;
    }
    let normalized = digits.trim_start_matches('0');
    if normalized.is_empty() {
        Some("0".to_owned())
    } else if negative {
        Some(format!("-{normalized}"))
    } else {
        Some(normalized.to_owned())
    }
}

/// Legacy ignores TypeError/ValueError on int(size). JSON numeric values
/// outside the exact representable range cannot preserve Python's arbitrary
/// integer input after serde decoding; fail closed rather than round it.
fn size_decimal(value: &Value) -> Result<Option<String>, DescriptorError> {
    let result = match value {
        Value::Bool(v) => Some(if *v { "1" } else { "0" }.to_owned()),
        Value::String(v) => parse_int_string(v),
        Value::Number(v) => {
            if let Some(value) = v.as_i64() {
                Some(value.to_string())
            } else if let Some(value) = v.as_u64() {
                Some(value.to_string())
            } else {
                let value = v
                    .as_f64()
                    .filter(|n| n.is_finite() && n.abs() <= 9_007_199_254_740_992.0)
                    .ok_or(DescriptorError::UnsupportedNumericSize)?;
                Some((value.trunc() as i64).to_string())
            }
        }
        _ => None,
    };
    Ok(result)
}

/// Copy the exact known non-null field shape without examining field content.
/// A non-list attachment value yields no descriptors; non-object slots are
/// skipped without renumbering. This is structure only, not a media grant.
pub(crate) fn normalize(raw: Option<&Value>) -> Result<Vec<Descriptor<'_>>, DescriptorError> {
    let Some(rows) = raw.and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut result = Vec::new();
    for (idx, row) in rows.iter().enumerate() {
        let Some(row) = row.as_object() else {
            continue;
        };
        let fields = FIELDS
            .iter()
            .filter_map(|&key| row.get(key).filter(|v| !v.is_null()).map(|v| (key, v)))
            .collect();
        let size_decimal = match row.get("size") {
            Some(value) => size_decimal(value)?,
            None => None,
        };
        result.push(Descriptor {
            idx,
            fields,
            size_decimal,
        });
    }
    Ok(result)
}

#[cfg(test)]
#[path = "inbox_attachment_descriptors_tests.rs"]
mod tests;
