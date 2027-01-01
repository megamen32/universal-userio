//! Fictional SDK parity at an injected inbound read boundary.
#[path = "../src/sms_read_adapter.rs"]
mod sms_read_adapter;
use sms_read_adapter::*;

fn row(sender: &str, message_id: &str, body: &str, received_at: f64) -> SmsInboundRow {
    SmsInboundRow {
        sender: sender.to_owned(),
        message_id: message_id.to_owned(),
        body: body.to_owned(),
        received_at,
    }
}

fn rows() -> Vec<SmsInboundRow> {
    vec![
        row("++fiction-a", "gw-fixture-one", "one", 1725312000.125),
        row("+fiction-b", "gw-fixture-two", "two", 0.0),
        row("fiction-a", "gw-fixture-three", "three", -0.5),
        row("+", "gw-fixture-empty", "ignored listing", 0.0),
        row("+fiction-a", "gw-fixture-one", "duplicate ID", 3.0),
        row(" fiction-a", "gw-fixture-space", "space is preserved", 0.0),
    ]
}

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
            Err("fixture unavailable")
        } else {
            Ok(rows())
        }
    }
}

fn texts(rows: Vec<SmsChatMessage>) -> Vec<String> {
    rows.into_iter().map(|m| m.text).collect()
}

#[test]
fn legacy_sdk_id_is_exact_sha256_prefix() {
    assert_eq!(stable_ref_id("gw-fixture-one"), 213470193207054);
    assert_eq!(stable_ref_id("gw-fixture-two"), 133116812847489);
    assert_eq!(stable_ref_id("gw-fixture-three"), 53097757192991);
    assert_eq!(stable_ref_id("absent"), 99864482723125);
    assert_eq!(stable_ref_id(""), 250348346448124);
}

#[test]
fn default_sdk_read_contract_and_one_snapshot_per_call() {
    let mut e = Fixture::default();
    let chats = list_chats(&mut e).unwrap();
    assert_eq!(
        chats.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        ["fiction-a", "fiction-b", " fiction-a"]
    );
    assert!(chats
        .iter()
        .all(|r| r.id == r.title && r.kind == "dm" && r.unread_count == 0 && r.username.is_none()));
    for (limit, expected) in [
        (1, vec!["one"]),
        (0, vec!["one", "three", "duplicate ID"]),
        (-1, vec!["one", "three"]),
        (i64::MIN, vec![]),
    ] {
        assert_eq!(
            texts(read_chat(&mut e, "++fiction-a", Some(limit)).unwrap()),
            expected
        );
    }
    assert!(read_chat(&mut e, "FICTION-A", None).unwrap().is_empty());
    assert_eq!(
        texts(read_chat(&mut e, " fiction-a", None).unwrap()),
        ["space is preserved"]
    );
    let m = read_message(&mut e, "fiction-a", stable_ref_id("gw-fixture-one"))
        .unwrap()
        .unwrap();
    assert_eq!(m.id, 213470193207054);
    assert_eq!(m.chat_id, "fiction-a");
    assert_eq!(m.sender_id.as_deref(), Some("fiction-a"));
    assert_eq!(m.text, "one");
    assert_eq!(
        m.date,
        Some(UtcDate {
            unix_seconds: 1725312000,
            microsecond: 125000
        })
    );
    assert!(!m.out);
    assert!(m.provider_message_id.is_none() && m.provider_reply_to_message_id.is_none());
    assert!(
        m.media_type.is_none()
            && m.filename.is_none()
            && m.caption.is_none()
            && m.reply_to_msg_id.is_none()
    );
    assert!(m.buttons.is_empty());
    assert!(read_message(&mut e, "fiction-b", m.id).unwrap().is_none());
    assert!(read_message(&mut e, "fiction-a", stable_ref_id("absent"))
        .unwrap()
        .is_none());
    let two = read_message(&mut e, "fiction-b", stable_ref_id("gw-fixture-two"))
        .unwrap()
        .unwrap();
    assert_eq!(two.date, None);
    let three = read_message(&mut e, "fiction-a", stable_ref_id("gw-fixture-three"))
        .unwrap()
        .unwrap();
    assert_eq!(
        three.date,
        Some(UtcDate {
            unix_seconds: -1,
            microsecond: 500000
        })
    );
    assert_eq!(e.calls, 12);
}

#[test]
fn legacy_utc_timestamp_microseconds_and_nonzero_rounded_zero() {
    for (value, seconds, micros) in [
        (0.0000005, 0, 0),
        (0.0000015, 0, 2),
        (-0.0000005, 0, 0),
        (-0.0000015, -1, 999998),
        (1.9999996, 2, 0),
    ] {
        let m = project_message(row("fiction-a", "fixture", "x", value)).unwrap();
        assert_eq!(
            m.date,
            Some(UtcDate {
                unix_seconds: seconds,
                microsecond: micros
            })
        );
    }
    for value in [f64::NAN, f64::INFINITY, 253402300800.0, -62135596801.0] {
        assert_eq!(
            project_message(row("fiction-a", "fixture", "x", value)),
            Err(SmsProjectionError::InvalidTimestamp)
        );
    }
}

#[test]
fn effect_errors_are_not_retried_or_converted_to_empty_history() {
    let mut e = Fixture {
        calls: 0,
        fail: true,
    };
    assert_eq!(
        list_chats(&mut e),
        Err(SmsReadError::Effect("fixture unavailable"))
    );
    assert_eq!(
        read_chat(&mut e, "fiction-a", None),
        Err(SmsReadError::Effect("fixture unavailable"))
    );
    assert_eq!(
        read_message(&mut e, "fiction-a", 0),
        Err(SmsReadError::Effect("fixture unavailable"))
    );
    assert_eq!(e.calls, 3);
}

#[test]
fn legacy_invalid_later_matching_row_not_masked_by_limit() {
    let rows = vec![
        row("fiction-a", "a", "one", 1.0),
        row("fiction-a", "b", "invalid", f64::NAN),
    ];
    assert_eq!(
        project_history(rows, "fiction-a", Some(1)),
        Err(SmsProjectionError::InvalidTimestamp)
    );
}
