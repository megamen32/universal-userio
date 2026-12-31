use super::*;
use serde_json::json;
#[test]
fn actual_ordinary_telegram_incoming_event_and_direct_plain_frame() {
    let event = json!({"route_id":"telegram","account_id":"telegram:fixture","event":{"event_type":"new_message","cursor":"00123","message":{"id":17,"peer_id":88,"message":"  original  ","date":"2024-01-02T03:04:05+00:00","outgoing":false,"sender_id":88,"reply_to_msg_id":5}}});
    let row = project_passive_incoming(&event, 1730000000.0).unwrap();
    assert_eq!(row.message_id, "telegram:fixture|88:17");
    assert_eq!(row.legacy_suffix, "88:17");
    assert_eq!(row.body, "  original  ");
    assert_eq!(row.cursor.as_deref(), Some("00123"));
    assert_eq!(row.reply_to, "5");
    assert_eq!(row.kind, "direct");
    assert!(newer_edit_observed(
        row.received_at,
        Some(row.received_at + 10.0),
        row.original_at,
        row.edited_at
    ));
    let mut bad = event.clone();
    bad["event"]["message"]["outgoing"] = json!(true);
    assert!(project_passive_incoming(&bad, 1730000000.0).is_err());
    let direct = json!({"route_id":"telegram","account_id":"telegram:fixture","message":{"schema":"universal.inbox.message.v1","source":"telegram","message_id":"telegram:fixture|88:17","sender":"88","peer_id":"88","body":"  original  ","received_at":row.received_at}});
    let direct = project_passive_incoming(&direct, 1730000000.0).unwrap();
    assert_eq!(direct.body, row.body);
    assert!(direct.cursor.is_none());
}
