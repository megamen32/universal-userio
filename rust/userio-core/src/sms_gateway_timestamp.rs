//! Narrow, proven SMS gateway ISO timestamp codec. No OS timezone access.
//! The existing Python reference accepts different ISO grammars by version;
//! unsupported forms are unavailable, never silently interpreted or dropped.
use crate::sms_message_projection::civil_days;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CivilTime {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub microsecond: i64,
}

/// A trusted runtime must resolve the offset for this exact naive civil
/// instant using the existing local-time semantics (including ambiguous and
/// nonexistent DST instants). None refuses; no assumed UTC or OS lookup.
pub trait VerifiedNaiveTimezone {
    fn offset_seconds_at(&self, civil: CivilTime) -> Option<i32>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimestampError {
    InvalidTimestamp,
    UnsupportedFormat,
    TimezoneUnavailable,
}

fn number(bytes: &[u8]) -> Result<i64, TimestampError> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return Err(TimestampError::UnsupportedFormat);
    }
    Ok(bytes
        .iter()
        .fold(0, |value, byte| value * 10 + i64::from(*byte - b'0')))
}

/// Convert one canonical extended ISO date/time, optional 3 or 6 digit
/// fraction (the proven intersection of Python reference versions), and
/// explicit Z/±HH:MM. Naive times require a verified per-instant offset.
/// Noncanonical fractions, basic ISO, week dates, offset seconds, etc. are
/// deliberately unsupported until reference parity is proven.
pub fn decode_timestamp(
    raw: &str,
    timezone: Option<&dyn VerifiedNaiveTimezone>,
) -> Result<f64, TimestampError> {
    let b = raw.as_bytes();
    if b.len() < 19
        || !raw.is_ascii()
        || b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return Err(TimestampError::UnsupportedFormat);
    }
    let mut civil = CivilTime {
        year: number(&b[0..4])?,
        month: number(&b[5..7])?,
        day: number(&b[8..10])?,
        hour: number(&b[11..13])?,
        minute: number(&b[14..16])?,
        second: number(&b[17..19])?,
        microsecond: 0,
    };
    let days =
        civil_days(civil.year, civil.month, civil.day).ok_or(TimestampError::InvalidTimestamp)?;
    if civil.hour > 23 || civil.minute > 59 || civil.second > 59 {
        return Err(TimestampError::InvalidTimestamp);
    }
    let mut tail = &b[19..];
    if tail.first() == Some(&b'.') {
        let n = tail[1..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if !matches!(n, 3 | 6) {
            return Err(TimestampError::UnsupportedFormat);
        }
        civil.microsecond = number(&tail[1..1 + n])? * if n == 3 { 1000 } else { 1 };
        tail = &tail[1 + n..];
    }
    let offset = match tail {
        [] => i64::from(
            timezone
                .and_then(|zone| zone.offset_seconds_at(civil))
                .ok_or(TimestampError::TimezoneUnavailable)?,
        ),
        [b'Z'] => 0,
        [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2] => {
            let hours = number(&[*h1, *h2])?;
            let minutes = number(&[*m1, *m2])?;
            let total = hours * 3600 + minutes * 60;
            if total >= 86_400 {
                return Err(TimestampError::InvalidTimestamp);
            }
            // Some Python versions normalize noncanonical offset minutes.
            // Do not guess equivalence for those unusual forms.
            if minutes > 59 {
                return Err(TimestampError::UnsupportedFormat);
            }
            if *sign == b'-' {
                -total
            } else {
                total
            }
        }
        _ => return Err(TimestampError::UnsupportedFormat),
    };
    if offset.abs() >= 86_400 {
        return Err(TimestampError::TimezoneUnavailable);
    }
    let seconds = days * 86_400 + civil.hour * 3600 + civil.minute * 60 + civil.second - offset;
    let micros = seconds * 1_000_000 + civil.microsecond;
    Ok(micros_to_timestamp(micros))
}

/// Correctly rounded binary64 of an integer microsecond count divided by
/// one million, as in Python timedelta.total_seconds(). Splitting seconds
/// and fractions into two f64 operations can double-round by one ULP.
/// Calendar years 1..9999 bound the ratio to normal binary64 exponents.
fn micros_to_timestamp(micros: i64) -> f64 {
    if micros == 0 {
        return 0.;
    }
    const DENOMINATOR: u128 = 1_000_000;
    let n = u128::from(micros.unsigned_abs());
    let mut exponent =
        (127 - n.leading_zeros()) as i32 - (127 - DENOMINATOR.leading_zeros()) as i32;
    let below = if exponent >= 0 {
        n < (DENOMINATOR << exponent as u32)
    } else {
        (n << (-exponent) as u32) < DENOMINATOR
    };
    if below {
        exponent -= 1;
    }
    // e <= 37 for the valid Gregorian range and e >= -20 for one µs.
    let scaled = n << (52 - exponent) as u32;
    let mut significand = scaled / DENOMINATOR;
    let remainder = scaled % DENOMINATOR;
    if remainder * 2 > DENOMINATOR || (remainder * 2 == DENOMINATOR && significand & 1 == 1) {
        significand += 1;
    }
    if significand == (1u128 << 53) {
        significand >>= 1;
        exponent += 1;
    }
    let sign = if micros < 0 { 1u64 << 63 } else { 0 };
    let bits = sign | (((exponent + 1023) as u64) << 52) | (significand as u64 - (1u64 << 52));
    f64::from_bits(bits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    struct FixedReferenceOffset(i32);
    impl VerifiedNaiveTimezone for FixedReferenceOffset {
        fn offset_seconds_at(&self, _: CivilTime) -> Option<i32> {
            Some(self.0)
        }
    }

    #[test]
    fn exact_python_reference_bits_and_types() {
        let cases: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/sms_gateway_timestamps_v1.json"
        ))
        .unwrap();
        for case in cases.as_array().unwrap() {
            let raw = case["raw"].as_str().unwrap();
            let zone = case["naive_offset_seconds"]
                .as_i64()
                .map(|seconds| FixedReferenceOffset(seconds as i32));
            let actual =
                decode_timestamp(raw, zone.as_ref().map(|z| z as &dyn VerifiedNaiveTimezone));
            match case.get("error").and_then(Value::as_str) {
                Some("invalid") => {
                    assert_eq!(actual, Err(TimestampError::InvalidTimestamp), "{raw}")
                }
                Some("timezone") => {
                    assert_eq!(actual, Err(TimestampError::TimezoneUnavailable), "{raw}")
                }
                Some("unsupported") => {
                    assert_eq!(actual, Err(TimestampError::UnsupportedFormat), "{raw}")
                }
                Some(other) => panic!("unknown fixture result {other}"),
                None => {
                    let bits =
                        u64::from_str_radix(case["expected_bits"].as_str().unwrap(), 16).unwrap();
                    assert_eq!(actual.unwrap().to_bits(), bits, "{raw}");
                }
            }
        }
    }
}
