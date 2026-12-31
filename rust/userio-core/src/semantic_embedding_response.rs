//! Provider-independent legacy embedding response identity and numeric
//! normalization. Inputs are selected configuration facts, batch cardinality
//! and an already parsed response. No text/body, provider, namespace,
//! authorization, readiness or transport effects.
use serde_json::Value;
use std::cmp::Ordering;
use unicode_general_category::{get_general_category, GeneralCategory};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EmbeddingTransport {
    Http,
    Mesh,
}

/// Existing response-identity opt-in, separately pinned per transport.
/// These are pure configuration inputs, not verified provider or owner facts.
pub struct EmbeddingResponseContract<'a> {
    pub identity_version: &'a str,
    pub expected_http_model: &'a str,
    pub expected_mesh_model: &'a str,
    pub dimensions: usize,
    pub batch_size: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EmbeddingResponseError {
    UnsupportedIdentityVersion,
    MissingIdentityPin,
    IdentityMismatch,
    IncompleteBatch,
    DimensionMismatch,
    MalformedResponse,
    InvalidNumeric,
}

impl EmbeddingResponseError {
    pub fn reason(self) -> &'static str {
        match self {
            Self::UnsupportedIdentityVersion => "unsupported embedding response identity version",
            Self::MissingIdentityPin => {
                "embedding response identity pin missing for selected transport"
            }
            Self::IdentityMismatch => "embedding response identity mismatch",
            Self::IncompleteBatch => "embeddings returned an incomplete batch",
            Self::DimensionMismatch => "embeddings dimension mismatch",
            Self::MalformedResponse => "invalid embedding response",
            Self::InvalidNumeric => "invalid embedding numeric value",
        }
    }
}

/// Exact legacy expected_response_model. Empty version retains the existing
/// unpinned path; v1 requires the selected transport's exact nonempty pin.
pub fn expected_response_model<'a>(
    contract: &EmbeddingResponseContract<'a>,
    transport: EmbeddingTransport,
) -> Result<Option<&'a str>, EmbeddingResponseError> {
    if contract.identity_version.is_empty() {
        return Ok(None);
    }
    if contract.identity_version != "v1" {
        return Err(EmbeddingResponseError::UnsupportedIdentityVersion);
    }
    let expected = match transport {
        EmbeddingTransport::Http => contract.expected_http_model,
        EmbeddingTransport::Mesh => contract.expected_mesh_model,
    };
    if expected.is_empty() {
        return Err(EmbeddingResponseError::MissingIdentityPin);
    }
    Ok(Some(expected))
}

// Canonical signed Python int ordering, without truncating ordinary decimal
// text indices or wrapping them into a machine integer. Python Unicode Nd
// runs are ordered decimal groups of ten, including contiguous math styles.
#[derive(Eq, PartialEq)]
pub(crate) struct IndexKey {
    negative: bool,
    digits: String,
}

impl IndexKey {
    pub(crate) fn canonical_decimal(&self) -> String {
        if self.negative {
            format!("-{}", self.digits)
        } else {
            self.digits.clone()
        }
    }
}

impl Ord for IndexKey {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.negative, other.negative) {
            (true, false) => Ordering::Less,
            (false, true) => Ordering::Greater,
            (a, _) => {
                let magnitude = self
                    .digits
                    .len()
                    .cmp(&other.digits.len())
                    .then_with(|| self.digits.cmp(&other.digits));
                if a {
                    magnitude.reverse()
                } else {
                    magnitude
                }
            }
        }
    }
}
impl PartialOrd for IndexKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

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

fn parse_index(raw: &str) -> Result<IndexKey, EmbeddingResponseError> {
    use EmbeddingResponseError::MalformedResponse;
    // Python int accepts Unicode decimal digits and single underscores
    // between digits; unlike str.strip it rejects U+001C..001F.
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
            if digits.len() == 4300 {
                return Err(MalformedResponse);
            }
            digits.push(char::from(b'0' + digit));
            previous_digit = true;
        } else if ch == '_' && previous_digit {
            previous_digit = false;
        } else {
            return Err(MalformedResponse);
        }
    }
    if digits.is_empty() || !previous_digit {
        return Err(MalformedResponse);
    }
    let magnitude = digits.trim_start_matches('0');
    let digits = if magnitude.is_empty() {
        "0".to_owned()
    } else {
        magnitude.to_owned()
    };
    Ok(IndexKey {
        negative: negative && digits != "0",
        digits,
    })
}

pub(crate) fn response_index(value: Option<&Value>) -> Result<IndexKey, EmbeddingResponseError> {
    use EmbeddingResponseError::MalformedResponse;
    match value {
        None => parse_index("0"), // legacy row.get("index", 0)
        Some(Value::Bool(value)) => parse_index(if *value { "1" } else { "0" }),
        Some(Value::String(value)) => parse_index(value),
        Some(Value::Number(value)) => {
            if let Some(integer) = value.as_i64() {
                return parse_index(&integer.to_string());
            }
            if let Some(integer) = value.as_u64() {
                return parse_index(&integer.to_string());
            }
            let float = value
                .as_f64()
                .filter(|v| v.is_finite())
                .ok_or(MalformedResponse)?;
            // Ordinary float indices follow Python truncation. JSON numbers
            // outside the exact f64-integer range may have lost their original
            // arbitrary precision during decoding; don't approximate order.
            if float.abs() > 9_007_199_254_740_992.0 {
                return Err(MalformedResponse);
            }
            parse_index(&(float.trunc() as i64).to_string())
        }
        _ => Err(MalformedResponse),
    }
}

pub(crate) fn falsey(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::Number(number) => number.as_f64() == Some(0.0),
        Value::String(value) => value.is_empty(),
        Value::Array(values) => values.is_empty(),
        Value::Object(object) => object.is_empty(),
        _ => false,
    }
}

fn rows_or_empty(value: Option<&Value>) -> Result<&[Value], EmbeddingResponseError> {
    match value {
        None => Ok(&[]),
        Some(value) if falsey(value) => Ok(&[]),
        Some(Value::Array(rows)) => Ok(rows),
        _ => Err(EmbeddingResponseError::MalformedResponse),
    }
}

fn vector_from_row(row: &Value, dimensions: usize) -> Result<Vec<f64>, EmbeddingResponseError> {
    use EmbeddingResponseError::*;
    let object = row.as_object().ok_or(MalformedResponse)?;
    let raw = rows_or_empty(object.get("embedding")).map_err(|_| DimensionMismatch)?;
    let mut vector = Vec::new();
    for value in raw {
        // Legacy isinstance(value, (int, float)) also includes bool.
        let numeric = match value {
            Value::Number(number) => Some(number.as_f64().ok_or(InvalidNumeric)?),
            Value::Bool(value) => Some(if *value { 1.0 } else { 0.0 }),
            _ => None,
        };
        if let Some(value) = numeric {
            if !value.is_finite() {
                return Err(InvalidNumeric);
            }
            vector.push(value);
        }
    }
    if dimensions == 0 || vector.len() != dimensions {
        return Err(DimensionMismatch);
    }
    // Python 3.12 sum uses compensated floating summation. The values are
    // nonnegative squares in original row order. Refuse nonfinite or
    // overflowed provider data rather than manufacture a zero/NaN vector.
    let mut hi = 0.0_f64;
    let mut lo = 0.0_f64;
    for value in &vector {
        let square = value * value;
        let next = hi + square;
        if !square.is_finite() || !next.is_finite() {
            return Err(InvalidNumeric);
        }
        if hi.abs() >= square.abs() {
            lo += (hi - next) + square;
        } else {
            lo += (square - next) + hi;
        }
        hi = next;
    }
    let norm = (hi + lo).sqrt();
    if !norm.is_finite() {
        return Err(InvalidNumeric);
    }
    if norm == 0.0 {
        return Ok(vec![0.0; dimensions]);
    }
    for value in &mut vector {
        *value /= norm;
        if !value.is_finite() {
            return Err(InvalidNumeric);
        }
    }
    Ok(vector)
}

/// Exact ordinary response ordering and count/dimension/model checks.
/// Stable sort preserves response order when Python integer indices tie
/// (including omitted index defaulting to zero). No partial batch escapes.
pub fn normalize_embedding_response(
    contract: &EmbeddingResponseContract<'_>,
    transport: EmbeddingTransport,
    response: &Value,
) -> Result<Vec<Vec<f64>>, EmbeddingResponseError> {
    let expected = expected_response_model(contract, transport)?;
    normalize_embedding_response_with_expected_model(
        expected,
        contract.dimensions,
        contract.batch_size,
        response,
    )
}

/// Same pure response validation after the applicable transport pin has
/// already been selected by the actual private configured request source.
/// This function supplies no response provenance or admission.
pub fn normalize_embedding_response_with_expected_model(
    expected: Option<&str>,
    dimensions: usize,
    batch_size: usize,
    response: &Value,
) -> Result<Vec<Vec<f64>>, EmbeddingResponseError> {
    use EmbeddingResponseError::*;
    if expected.is_some_and(|model| {
        response
            .as_object()
            .and_then(|o| o.get("model"))
            .and_then(Value::as_str)
            != Some(model)
    }) {
        return Err(IdentityMismatch);
    }
    let object = response.as_object().ok_or(MalformedResponse)?;
    let rows = rows_or_empty(object.get("data"))?;
    let mut indexed = Vec::with_capacity(rows.len());
    for row in rows {
        let object = row.as_object().ok_or(MalformedResponse)?;
        indexed.push((response_index(object.get("index"))?, row));
    }
    indexed.sort_by(|left, right| left.0.cmp(&right.0));
    if indexed.len() != batch_size {
        return Err(IncompleteBatch);
    }
    indexed
        .into_iter()
        .map(|(_, row)| vector_from_row(row, dimensions))
        .collect()
}

#[cfg(test)]
#[path = "semantic_embedding_response_tests.rs"]
mod tests;
