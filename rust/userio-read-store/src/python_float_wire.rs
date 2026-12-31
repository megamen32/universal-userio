//! Shared exact finite Python JSON float wire serialization.
// serde_json 1.0.157 already pins zmij 1.0.23, whose formatter emits
// the shortest correctly rounded decimal representation of an f64.
// CPython's float repr uses the same shortest-roundtrip digits, but a
// different presentation: exponent outside [-4, 16), explicit exponent
// sign and at least two digits, and .0 for fixed-point integral floats.
// Move only the decimal point and trailing zeros, never round the value.
// Refuse an unexpected formatter shape or a non-bit-exact roundtrip.
pub(crate) fn python_float(value: f64) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    let encoded = serde_json::to_string(&value).ok()?;
    let (negative, unsigned) = match encoded.strip_prefix('-') {
        Some(v) => (true, v),
        None => (false, encoded.as_str()),
    };
    if negative != value.is_sign_negative() || unsigned.len() > 64 {
        return None;
    }
    let (mantissa, exponent) = match unsigned.split_once('e') {
        Some((m, e)) => (m, e.parse::<i32>().ok()?),
        None => (unsigned, 0),
    };
    if !(-324..=308).contains(&exponent) {
        return None;
    }
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    if whole.is_empty()
        || !whole.bytes().all(|b| b.is_ascii_digit())
        || !fraction.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let all = format!("{whole}{fraction}");
    let sign = if negative { "-" } else { "" };
    let output = match all.bytes().position(|b| b != b'0') {
        None => format!("{sign}0.0"),
        Some(first) => {
            let adjusted = exponent + whole.len() as i32 - first as i32 - 1;
            if !(-324..=308).contains(&adjusted) {
                return None;
            }
            let digits = all[first..].trim_end_matches('0');
            if digits.is_empty() || digits.len() > 17 {
                return None;
            }
            let mut out = sign.to_owned();
            if !(-4..16).contains(&adjusted) {
                out.push_str(&digits[..1]);
                if digits.len() > 1 {
                    out.push('.');
                    out.push_str(&digits[1..]);
                }
                let exponent_sign = if adjusted < 0 { '-' } else { '+' };
                out.push_str(&format!("e{exponent_sign}{:02}", adjusted.unsigned_abs()));
            } else if adjusted < 0 {
                out.push_str("0.");
                out.push_str(&"0".repeat((-adjusted - 1) as usize));
                out.push_str(digits);
            } else {
                let point = adjusted as usize + 1;
                if point >= digits.len() {
                    out.push_str(digits);
                    out.push_str(&"0".repeat(point - digits.len()));
                    out.push_str(".0");
                } else {
                    out.push_str(&digits[..point]);
                    out.push('.');
                    out.push_str(&digits[point..]);
                }
            }
            out
        }
    };
    (output.parse::<f64>().ok()?.to_bits() == value.to_bits()).then_some(output)
}
