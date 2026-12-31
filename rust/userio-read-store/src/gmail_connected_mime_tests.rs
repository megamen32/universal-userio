use super::*;
#[test]
fn actual_legacy_connected_gmail_mime_fixtures() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/gmail_connected_mime_legacy.json"
    ))
    .unwrap();
    for case in fixture.as_object().unwrap().values() {
        let observation = GmailImapObservation {
            uid_validity: 42,
            initial: true,
            messages: vec![RawGmailMessage {
                uid: 21,
                rfc822: case["raw"].as_str().unwrap().as_bytes().to_vec(),
            }],
            candidate_cursor: Some("42:21".into()),
        };
        let read = project_observation("email:fixture", observation, 1730000000.0).unwrap();
        assert_eq!(read.candidate_cursor.as_deref(), Some("42:21"));
        let row = &read.messages[0];
        assert_eq!(row.message_id, "email:fixture:42:21");
        assert_eq!(row.sender, case["sender"].as_str().unwrap());
        assert_eq!(row.body, case["body"].as_str().unwrap());
        assert_eq!(row.received_at, case["received_at"].as_f64().unwrap());
        assert_eq!(
            row.reconciliation,
            case["reconciliation"].as_bool().unwrap()
        );
    }
}
#[test]
fn unsupported_mime_does_not_return_candidate() {
    let observation=GmailImapObservation{uid_validity:42,initial:true,messages:vec![RawGmailMessage{uid:21,rfc822:b"From: fixture@example.invalid\r\nContent-Type: multipart/related; boundary=broken\r\n\r\n--broken\r\nContent-Type: text/html\r\n\r\n<p>ambiguous root</p>\r\n--broken--\r\n".to_vec()}],candidate_cursor:Some("42:21".into())};
    assert!(project_observation("email:fixture", observation, 1730000000.0).is_err());
}
