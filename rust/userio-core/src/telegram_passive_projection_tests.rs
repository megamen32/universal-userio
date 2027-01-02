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
    bad["event"]["origin"] = json!("foreign");
    assert!(project_passive_incoming(&bad, 1730000000.0).is_err());
    bad["event"]["origin"] = json!("connector");
    bad["event"]["message"]["sender_id"] = json!(123);
    let observed = project_passive_incoming(&bad, 1730000000.0).unwrap();
    assert_eq!(
        observed.outgoing_origin,
        Some(PassiveOutgoingOrigin::Connector)
    );
    assert_eq!(observed.sender, "88");

    let direct = json!({"route_id":"telegram","account_id":"telegram:fixture","message":{"schema":"universal.inbox.message.v1","source":"telegram","message_id":"telegram:fixture|88:17","sender":"88","peer_id":"88","body":"  original  ","received_at":row.received_at}});
    let direct = project_passive_incoming(&direct, 1730000000.0).unwrap();
    assert_eq!(direct.body, row.body);
    assert!(direct.cursor.is_none());
}

#[test]
fn actual_passive_read_and_gap_control_shapes() {
    let read = json!({"route_id":"telegram","account_id":"telegram:fixture","event":{"event_type":"message_read","cursor":"0001","inbox":false,"peer_id":88,"max_id":10}});
    let control = project_passive_control(&read).unwrap().unwrap();
    assert!(
        matches!(control,PassiveTelegramControl::OutboxRead{ref account,ref cursor,ref peer,maximum:Some(10)} if account=="telegram:fixture" && cursor=="0001" && peer=="88")
    );
    let mut bad = read.clone();
    bad["event"]["inbox"] = json!(true);
    assert!(project_passive_control(&bad).is_err());
    let mut bad = read.clone();
    bad["event"]["max_id"] = json!(-1);
    assert!(project_passive_control(&bad).is_err());
    let gap = json!({"route_id":"telegram","account_id":"telegram:fixture","event":{"event_type":"gap_detected","cursor":"0002"}});
    assert!(matches!(
        project_passive_control(&gap).unwrap(),
        Some(PassiveTelegramControl::GapDetected { .. })
    ));
}

#[test]
fn actual_passive_photo_document_ordinals_without_locator_or_enrichment() {
    let mut frame = json!({"route_id":"telegram","account_id":"telegram:fixture","message":{"schema":"universal.inbox.message.v1","source":"telegram","message_id":"telegram:fixture|88:31","sender":"88","peer_id":"88","body":"","direction":"incoming","attachments":[{"kind":"photo","content_type":"image/jpeg","provider_media_id":"photo:123"},null,{"kind":"doc","filename":"fixture.txt","size":"42","provider_media_id":"document:-456"}]}});
    let observed = project_passive_incoming(&frame, 1730000000.0).unwrap();
    assert_eq!(observed.attachments.len(), 2);
    assert_eq!(observed.attachments[0].filename, "attachment-0");
    assert_eq!(observed.attachments[1].idx, 2);
    assert_eq!(observed.attachments[1].size, Some(42));
    frame["message"]["attachments"][0]["provider_media_id"] = json!("access-hash:123");
    assert!(project_passive_incoming(&frame, 1730000000.0).is_err());
    frame["message"]["attachments"][0]["provider_media_id"] = json!("photo:123");
    frame["message"]["attachments"][0]["src"] = json!("https://example.invalid/fixture");
    assert!(project_passive_incoming(&frame, 1730000000.0).is_err());
}

#[test]
fn actual_passive_direct_profile_uses_existing_canonical_whitelist() {
    let frame = json!({"route_id":"telegram","account_id":"telegram:fixture","message":{"schema":"universal.inbox.message.v1","source":"telegram","message_id":"telegram:fixture|88:31","sender":"88","sender_name":"  Fixture name  ","peer_id":"88","body":"synthetic","direction":"incoming","peer_profile":{"username":"fixture_handle","first_name":"Fictional","unknown":"discarded"}}});
    let observed = project_passive_incoming(&frame, 1730000000.0).unwrap();
    let profile = observed.profile.unwrap();
    assert_eq!(profile.username, "fixture_handle");
    assert_eq!(profile.first_name, "Fictional");
    assert_eq!(profile.last_name, "");
    assert_eq!(profile.phone, "");
    assert_eq!(observed.sender_name, "Fixture name");
}

#[test]
fn actual_grammers_media_kinds_are_retained_without_enrichment() {
    for (kind, identity) in [
        ("document", Some("document:123")),
        ("voice", Some("document:124")),
        ("video", Some("document:125")),
        ("telegram_media", None),
    ] {
        let frame = json!({"route_id":"telegram","account_id":"telegram:123","message":{"schema":"universal.inbox.message.v1","source":"telegram","message_id":"telegram:123|88:31","sender":"88","peer_id":"88","body":"","direction":"incoming","attachments":[{"kind":kind,"provider_media_id":identity}]}});
        let observed = project_passive_incoming(&frame, 1730000000.0).unwrap();
        assert_eq!(observed.attachments[0].kind, kind);
        assert_eq!(
            observed.attachments[0].provider_media_id.as_deref(),
            identity
        );
    }
}
