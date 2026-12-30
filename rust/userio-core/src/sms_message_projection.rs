//! Shared pure SMS SDK message display; no provider, account selection or effects.
use serde_json::{json, Value};

/// Exact UTC timestamp at the SDK datetime's microsecond resolution. A zero
/// input timestamp is absent; a nonzero timestamp rounding to zero is present.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UtcDate {
    pub unix_seconds: i64,
    pub microsecond: u32,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SmsChatMessage {
    pub chat_id: String,
    pub id: u64,
    pub text: String,
    pub sender_id: Option<String>,
    pub date: Option<UtcDate>,
    pub media_type: Option<String>,
    pub filename: Option<String>,
    pub caption: Option<String>,
    pub buttons: Vec<Vec<String>>,
    pub out: bool,
    pub reply_to_msg_id: Option<u64>,
    pub provider_message_id: Option<String>,
    pub provider_reply_to_message_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SmsProjectionError {
    InvalidTimestamp,
}

fn utc_date(received_at: f64) -> Result<Option<UtcDate>, SmsProjectionError> {
    if received_at == 0.0 {
        return Ok(None);
    }
    // datetime.fromtimestamp in UTC accepts years 1..9999; check the range
    // again after rounding. Split the whole seconds before multiplying the
    // fractional portion, avoiding precision loss at contemporary epochs.
    const MIN: i64 = -62_135_596_800;
    const MAX: i64 = 253_402_300_799;
    let whole = received_at.trunc();
    if !whole.is_finite() || whole < (MIN - 1) as f64 || whole > (MAX + 1) as f64 {
        return Err(SmsProjectionError::InvalidTimestamp);
    }
    let micros = ((received_at - whole) * 1_000_000.0).round_ties_even() as i64;
    let unix_seconds = whole as i64 + micros.div_euclid(1_000_000);
    if !(MIN..=MAX).contains(&unix_seconds) {
        return Err(SmsProjectionError::InvalidTimestamp);
    }
    Ok(Some(UtcDate {
        unix_seconds,
        microsecond: micros.rem_euclid(1_000_000) as u32,
    }))
}

/// Already normalized sender, preselected 48-bit SDK display ID and decoded
/// body/time. The caller retains all peer selection, read admission and I/O.
pub fn project_message(
    sender: String,
    id: u64,
    body: String,
    received_at: f64,
) -> Result<SmsChatMessage, SmsProjectionError> {
    Ok(SmsChatMessage {
        chat_id: sender.clone(),
        id,
        text: body,
        sender_id: Some(sender),
        date: utc_date(received_at)?,
        media_type: None,
        filename: None,
        caption: None,
        buttons: Vec::new(),
        out: false,
        reply_to_msg_id: None,
        provider_message_id: None,
        provider_reply_to_message_id: None,
    })
}

pub(crate) fn evaluate(input: &Value) -> Result<Value, &'static str> {
    if !crate::command::keys(input, &["sender", "id", "body", "received_at"]) {
        return Err("invalid_request");
    }
    let sender = input["sender"].as_str().ok_or("invalid_request")?;
    let id = input["id"]
        .as_u64()
        .filter(|id| *id < (1u64 << 48))
        .ok_or("invalid_request")?;
    let body = input["body"].as_str().ok_or("invalid_request")?;
    let received_at = input["received_at"].as_f64().ok_or("invalid_request")?;
    let message = project_message(sender.to_owned(), id, body.to_owned(), received_at)
        .map_err(|_| "invalid_timestamp")?;
    sms_sdk_message(&message).map_err(|_| "invalid_timestamp")
}

/// Gregorian civil date from UTC days since Unix epoch. This is only
/// presentation of the timestamp already projected by the SDK adapter.
fn civil_date(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    (year + if month <= 2 { 1 } else { 0 }, month, day)
}

/// Inverse of the existing Gregorian UTC display calendar. Round-trip
/// validation rejects nonexistent civil dates without a second leap-day rule.
pub(crate) fn civil_days(year: i64, month: i64, day: i64) -> Option<i64> {
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    (civil_date(days) == (year, month, day)).then_some(days)
}

pub fn utc_iso(date: UtcDate) -> Result<String, SmsProjectionError> {
    const MIN: i64 = -62_135_596_800;
    const MAX: i64 = 253_402_300_799;
    if !(MIN..=MAX).contains(&date.unix_seconds) || date.microsecond >= 1_000_000 {
        return Err(SmsProjectionError::InvalidTimestamp);
    }
    let (year, month, day) = civil_date(date.unix_seconds.div_euclid(86_400));
    let seconds = date.unix_seconds.rem_euclid(86_400);
    let mut iso = format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        seconds / 3_600,
        (seconds / 60) % 60,
        seconds % 60
    );
    if date.microsecond != 0 {
        iso.push_str(&format!(".{:06}", date.microsecond));
    }
    iso.push_str("+00:00");
    Ok(iso)
}

pub fn sms_sdk_message(message: &SmsChatMessage) -> Result<Value, SmsProjectionError> {
    let date = message.date.map(utc_iso).transpose()?;
    Ok(json!({
        "chat_id": message.chat_id, "id": message.id, "text": message.text,
        "sender_id": message.sender_id, "date": date,
        "media_type": message.media_type, "filename": message.filename,
        "caption": message.caption, "buttons": message.buttons, "out": message.out,
        "reply_to_msg_id": message.reply_to_msg_id,
        "provider_message_id": message.provider_message_id,
        "provider_reply_to_message_id": message.provider_reply_to_message_id,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actual_command_projects_exact_sdk_fields_and_utc_boundaries() {
        for (stamp, expected) in [
            (0., Value::Null),
            (1700000000.125, json!("2023-11-14T22:13:20.125000+00:00")),
            (-0.000002, json!("1969-12-31T23:59:59.999998+00:00")),
            (0.0000001, json!("1970-01-01T00:00:00+00:00")),
        ] {
            let input = json!({"sender":"fixture","id":123,"body":"✓","received_at":stamp});
            let actual = crate::command::execute_pure(&json!({"version":1,"request_id":"fixture",
                "operation":"adapter.sms.project_message","input":input}));
            assert_eq!(
                actual,
                json!({"version":1,"request_id":"fixture","ok":true,"result":{
                    "chat_id":"fixture","id":123,"text":"✓","sender_id":"fixture","date":expected,
                    "media_type":null,"filename":null,"caption":null,"buttons":[],"out":false,
                    "reply_to_msg_id":null,"provider_message_id":null,"provider_reply_to_message_id":null
                }})
            );
        }
    }

    #[test]
    fn invalid_identity_shape_and_out_of_range_time_are_refused() {
        let mut input = json!({"sender":"fixture","id":123,"body":"","received_at":0});
        input["id"] = json!(1u64 << 48);
        assert!(evaluate(&input).is_err());
        input["id"] = json!(123);
        input["received_at"] = json!(253402300800.);
        assert_eq!(evaluate(&input), Err("invalid_timestamp"));
        input["received_at"] = json!(0);
        input["extra"] = json!("fictional");
        assert!(evaluate(&input).is_err());
    }
}
