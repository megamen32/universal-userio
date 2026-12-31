//! Private next-version SDK glue for an existing bound SMS read port.
//!
//! The direct SDK returns plain arrays or one nullable message. Do not
//! advertise connector-v1 stored or live history: those are maintained by
//! the existing mirror. No route, provider binding, or authority construction.

use crate::sms_read_adapter::{
    self, SmsChatMessage, SmsChatSummary, SmsProjectionError, SmsReadEffects, SmsReadError, UtcDate,
};
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SmsSdkRead<'a> {
    ListChats,
    History { peer: &'a str, limit: Option<i64> },
    Message { peer: &'a str, id: u64 },
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum SmsSdkError<E> {
    Unbound,
    Read(SmsReadError<E>),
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

fn utc_iso(date: UtcDate) -> Result<String, SmsProjectionError> {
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

fn sms_sdk_summary(summary: &SmsChatSummary) -> Value {
    // Same exact SDK fields as adapter_read_sdk in the core crate, which is
    // crate-private. A single shared DTO exporter can be integrated later;
    // this module does not change it or infer absent fields.
    json!({ "id": summary.id, "title": summary.title, "username": summary.username,
        "kind": summary.kind, "unread_count": summary.unread_count })
}

fn sms_sdk_message(message: &SmsChatMessage) -> Result<Value, SmsProjectionError> {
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

pub(crate) fn read_sms_sdk<E: SmsReadEffects>(
    effects: Option<&mut E>,
    request: SmsSdkRead<'_>,
) -> Result<Value, SmsSdkError<E::Error>> {
    let effects = effects.ok_or(SmsSdkError::Unbound)?;
    let projection = |error| SmsSdkError::Read(SmsReadError::Projection(error));
    match request {
        SmsSdkRead::ListChats => sms_read_adapter::list_chats(effects)
            .map(|rows| Value::Array(rows.iter().map(sms_sdk_summary).collect()))
            .map_err(SmsSdkError::Read),
        SmsSdkRead::History { peer, limit } => {
            let rows =
                sms_read_adapter::read_chat(effects, peer, limit).map_err(SmsSdkError::Read)?;
            rows.iter()
                .map(sms_sdk_message)
                .collect::<Result<Vec<_>, _>>()
                .map(Value::Array)
                .map_err(projection)
        }
        SmsSdkRead::Message { peer, id } => {
            let row =
                sms_read_adapter::read_message(effects, peer, id).map_err(SmsSdkError::Read)?;
            row.as_ref()
                .map(sms_sdk_message)
                .transpose()
                .map(|message| message.unwrap_or(Value::Null))
                .map_err(projection)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sms_read_adapter::{stable_ref_id, SmsInboundRequest, SmsInboundRow};

    #[derive(Default)]
    struct Fixture {
        calls: usize,
        fail: bool,
    }
    impl SmsReadEffects for Fixture {
        type Error = &'static str;
        fn inbound(&mut self, _: SmsInboundRequest) -> Result<Vec<SmsInboundRow>, Self::Error> {
            self.calls += 1;
            if self.fail {
                Err("fixture error")
            } else {
                Ok(vec![SmsInboundRow {
                    sender: "++fiction-a".into(),
                    message_id: "gw-fixture-one".into(),
                    body: "sample".into(),
                    received_at: 1725312000.125,
                }])
            }
        }
    }

    #[test]
    fn actual_sms_sdk_preserves_return_shape_stable_id_and_unbound_error() {
        let mut f = Fixture::default();
        assert_eq!(
            read_sms_sdk::<Fixture>(None, SmsSdkRead::ListChats),
            Err(SmsSdkError::Unbound)
        );
        assert_eq!(f.calls, 0);
        let list = read_sms_sdk(Some(&mut f), SmsSdkRead::ListChats).unwrap();
        assert_eq!(
            list[0],
            json!({"id":"fiction-a","title":"fiction-a","username":null,"kind":"dm","unread_count":0})
        );
        let page = read_sms_sdk(
            Some(&mut f),
            SmsSdkRead::History {
                peer: "fiction-a",
                limit: Some(1),
            },
        )
        .unwrap();
        let id = stable_ref_id("gw-fixture-one");
        let one = read_sms_sdk(
            Some(&mut f),
            SmsSdkRead::Message {
                peer: "fiction-a",
                id,
            },
        )
        .unwrap();
        assert_eq!(page[0], one);
        assert_eq!(one["id"], id);
        assert_eq!(one["date"], "2024-09-02T21:20:00.125000+00:00");
        assert!(one["provider_message_id"].is_null());
        assert_eq!(
            read_sms_sdk(Some(&mut f), SmsSdkRead::Message { peer: "other", id }),
            Ok(Value::Null)
        );
        f.fail = true;
        assert_eq!(
            read_sms_sdk(Some(&mut f), SmsSdkRead::ListChats),
            Err(SmsSdkError::Read(SmsReadError::Effect("fixture error")))
        );
        assert_eq!(f.calls, 5);
    }

    #[test]
    fn python_isoformat_utc_calendar_and_microsecond_boundaries() {
        for (unix_seconds, microsecond, expected) in [
            (-62_135_596_800, 0, "0001-01-01T00:00:00+00:00"),
            (-1, 999998, "1969-12-31T23:59:59.999998+00:00"),
            (0, 0, "1970-01-01T00:00:00+00:00"),
            (951_782_400, 0, "2000-02-29T00:00:00+00:00"),
            (253_402_300_799, 999999, "9999-12-31T23:59:59.999999+00:00"),
        ] {
            assert_eq!(
                utc_iso(UtcDate {
                    unix_seconds,
                    microsecond
                })
                .unwrap(),
                expected
            );
        }
        assert_eq!(
            utc_iso(UtcDate {
                unix_seconds: 0,
                microsecond: 1_000_000
            }),
            Err(SmsProjectionError::InvalidTimestamp)
        );
    }
}
