//! Final display score from existing Python search._hit: round(float(score), 6).
//! This runs after ranking/selection; never replace the unrounded sort key.
//! The caller supplies the existing normalized float, not arbitrary JSON or
//! provider authority. Non-finite scores cannot be emitted as valid JSON.

pub(crate) fn prepare_search_score(score: f64) -> Result<f64, &'static str> {
    if !score.is_finite() {
        return Err("invalid_search_presentation");
    }
    // Both Python's ndigits round and fixed-precision float formatting round
    // the exact represented binary value to decimal, ties-to-even. Parsing
    // that decimal gives the nearest representable binary value, retaining
    // signed zero. Multiplying by 1e6 first loses information at half steps.
    // The string is bounded by the maximum decimal width of a finite f64.
    format!("{score:.6}")
        .parse::<f64>()
        .map_err(|_| "invalid_search_presentation")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn bits(value: &Value) -> u64 {
        u64::from_str_radix(value.as_str().unwrap(), 16).unwrap()
    }

    #[test]
    fn exact_python_round_bit_patterns() {
        let cases: Value =
            serde_json::from_str(include_str!("../tests/fixtures/search_score_rounding.json"))
                .unwrap();
        for case in cases.as_array().unwrap() {
            let input = f64::from_bits(bits(&case["input_bits"]));
            let actual = prepare_search_score(input).unwrap();
            assert_eq!(
                actual.to_bits(),
                bits(&case["rounded_bits"]),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn nonfinite_cannot_be_displayed_as_json_score() {
        for score in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(
                prepare_search_score(score),
                Err("invalid_search_presentation")
            );
        }
    }
}
