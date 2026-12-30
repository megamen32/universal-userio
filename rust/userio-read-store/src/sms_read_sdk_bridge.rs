//! Private next-version SDK glue for an existing bound SMS read port.
//!
//! The direct SDK returns plain arrays or one nullable message. Do not
//! advertise connector-v1 stored or live history: those are maintained by
//! the existing mirror. No route, provider binding, or authority construction.

use crate::sms_read_adapter::{
    self, SmsChatSummary, SmsProjectionError, SmsReadEffects, SmsReadError,
};
use serde_json::{json, Value};
use userio_core::sms_message_projection::sms_sdk_message;
#[cfg(test)]
use userio_core::sms_message_projection::{utc_iso, UtcDate};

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


pub(crate) fn read_sms_sdk<E: SmsReadEffects>(
    effects: Option<&mut E>,
    request: SmsSdkRead<'_>,
) -> Result<Value, SmsSdkError<E::Error>> {
    let effects = effects.ok_or(SmsSdkError::Unbound)?;
    let projection = |error| SmsSdkError::Read(SmsReadError::Projection(error));
    match request {
        SmsSdkRead::ListChats => sms_read_adapter::list_chats(effects)
            .map(|rows| Value::Array(rows.iter().map(SmsChatSummary::to_sdk_value).collect()))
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
