//! Dependency-free ordinary explicit-offset ISO datetime codec for
//! inbound_connector._event's datetime.fromisoformat(...).timestamp().
//! Existing stored-account producer emits UTC datetime.isoformat(). No host
//! clock or local timezone is read; naive dates require separate trusted
//! timezone configuration. Exotic ISO week dates remain unsupported.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DateError {
    Invalid,
    UnsupportedFormat,
    LocalTimezoneUnavailable,
}

const MICROS: i64 = 1_000_000;
const DAY: i64 = 86_400;

fn decimal(bytes: &[u8]) -> Result<u32, DateError> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return Err(DateError::Invalid);
    }
    Ok(bytes.iter().fold(0, |n, b| n * 10 + u32::from(*b - b'0')))
}

fn leap(year: u32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}
fn days_before_year(year: u32) -> i64 {
    let y = i64::from(year - 1);
    365 * y + y / 4 - y / 100 + y / 400
}

fn calendar(raw: &str) -> Result<(i64, &str), DateError> {
    let bytes = raw.as_bytes();
    if bytes.get(4) == Some(&b'W') || bytes.get(4..6) == Some(&b"-W"[..]) {
        return Err(DateError::UnsupportedFormat);
    }
    let extended = bytes.get(4) == Some(&b'-');
    let width = if extended { 10 } else { 8 };
    let date = raw.get(..width).ok_or(DateError::Invalid)?.as_bytes();
    let (year, month, day) = if extended {
        if date[7] != b'-' {
            return Err(DateError::Invalid);
        }
        (
            decimal(&date[..4])?,
            decimal(&date[5..7])?,
            decimal(&date[8..10])?,
        )
    } else {
        (
            decimal(&date[..4])?,
            decimal(&date[4..6])?,
            decimal(&date[6..8])?,
        )
    };
    if year == 0 || year > 9999 || !(1..=12).contains(&month) {
        return Err(DateError::Invalid);
    }
    let months = [
        31,
        if leap(year) { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if day == 0 || day > months[(month - 1) as usize] {
        return Err(DateError::Invalid);
    }
    let earlier: u32 = months[..(month - 1) as usize].iter().sum();
    Ok((
        days_before_year(year) - days_before_year(1970) + i64::from(earlier + day - 1),
        &raw[width..],
    ))
}

#[derive(Clone, Copy)]
struct Hms {
    hours: u32,
    minutes: u32,
    seconds: u32,
    micros: u32,
}
impl Hms {
    fn whole_seconds(self) -> i64 {
        i64::from(self.hours * 3600 + self.minutes * 60 + self.seconds)
    }
}

/// Ordinary Python ISO time forms, colon-separated or compact, with fractional
/// seconds truncated to six digits (never rounded). Fractions on shorter time
/// forms also mean fractional seconds, as in Python's parser.
fn hms(raw: &str) -> Result<Hms, DateError> {
    let (base, fraction) = match raw.find(['.', ',']) {
        Some(i) => (&raw[..i], Some(&raw[i + 1..])),
        None => (raw, None),
    };
    let b = base.as_bytes();
    let (hours, minutes, seconds) = match b.len() {
        2 => (decimal(b)?, 0, 0),
        4 => (decimal(&b[..2])?, decimal(&b[2..])?, 0),
        5 if b[2] == b':' => (decimal(&b[..2])?, decimal(&b[3..])?, 0),
        6 => (decimal(&b[..2])?, decimal(&b[2..4])?, decimal(&b[4..])?),
        8 if b[2] == b':' && b[5] == b':' => {
            (decimal(&b[..2])?, decimal(&b[3..5])?, decimal(&b[6..])?)
        }
        _ => return Err(DateError::Invalid),
    };
    let micros = if let Some(fraction) = fraction {
        let b = fraction.as_bytes();
        if b.is_empty() || !b.iter().all(u8::is_ascii_digit) {
            return Err(DateError::UnsupportedFormat);
        }
        let count = b.len().min(6);
        decimal(&b[..count])? * 10_u32.pow((6 - count) as u32)
    } else {
        0
    };
    Ok(Hms {
        hours,
        minutes,
        seconds,
        micros,
    })
}

pub(crate) fn timestamp(raw: &str) -> Result<f64, DateError> {
    let (days, tail) = calendar(raw)?;
    let Some(separator) = tail.chars().next() else {
        return Err(DateError::LocalTimezoneUnavailable);
    };
    // Python accepts one Unicode date/time separator. Ordinary producer uses T.
    let time = &tail[separator.len_utf8()..];
    let tz_index = time.find(['+', '-', 'Z']);
    let local = hms(tz_index.map_or(time, |i| &time[..i]))?;
    if local.hours > 23 || local.minutes > 59 || local.seconds > 59 {
        return Err(DateError::Invalid);
    }
    let offset = match tz_index {
        None => return Err(DateError::LocalTimezoneUnavailable),
        Some(i) if &time[i..] == "Z" => 0,
        Some(i) => {
            let zone = &time[i..];
            let sign = match zone.as_bytes()[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return Err(DateError::Invalid),
            };
            let zone = hms(&zone[1..])?;
            let seconds = zone.whole_seconds();
            // Python normalizes offset minutes/seconds into total seconds;
            // it treats zero whole offset as UTC even with a fraction.
            let micros = if seconds == 0 {
                0
            } else {
                i64::from(zone.micros)
            };
            let magnitude = seconds * MICROS + micros;
            if magnitude >= DAY * MICROS {
                return Err(DateError::Invalid);
            }
            sign * magnitude
        }
    };
    // Calendar year 1..9999 and <24h offset bound every component inside i64.
    let micros = (days * DAY + local.whole_seconds()) * MICROS + i64::from(local.micros) - offset;
    // Keep the whole seconds exactly representable even at calendar bounds;
    // fractional remainder preserves ordinary Python microsecond precision.
    let whole = micros / MICROS;
    let remainder = micros % MICROS;
    Ok(whole as f64 + remainder as f64 / MICROS as f64)
}

/// Only the pure timestamp metadata crosses this command. The registered
/// connector caller retains account/route/event authority and persistence.
pub(crate) fn evaluate(input: &serde_json::Value) -> Result<serde_json::Value, &'static str> {
    if !crate::command::keys(input, &["date"]) {
        return Err("invalid_request");
    }
    let raw = input["date"]
        .as_str()
        .filter(|s| s.len() <= 128)
        .ok_or("invalid_date")?;
    let time = timestamp(raw).map_err(|_| "invalid_date")?;
    Ok(serde_json::json!({"timestamp": time}))
}

#[cfg(test)]
#[path = "telegram_event_date_tests.rs"]
mod tests;
