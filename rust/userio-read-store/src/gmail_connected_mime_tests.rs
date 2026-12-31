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

#[test]
fn actual_mime_attachment_presence_is_not_discarded_by_row_observation() {
    let raw=b"From: sender@example.invalid\r\nSubject: fixture\r\nContent-Type: multipart/mixed; boundary=fixture\r\n\r\n--fixture\r\nContent-Type: text/plain\r\n\r\nhello\r\n--fixture\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=fixture.bin\r\n\r\nfixture bytes\r\n--fixture--\r\n";
    let observed = project_observation(
        "email:fixture",
        GmailImapObservation {
            uid_validity: 42,
            initial: true,
            messages: vec![RawGmailMessage {
                uid: 21,
                rfc822: raw.to_vec(),
            }],
            candidate_cursor: Some("42:21".into()),
        },
        1730000000.0,
    )
    .unwrap();
    assert!(observed.messages[0].attachments_present);
    assert_eq!(observed.uid_validity, 42);
    assert!(observed.initial);
}

#[test]
fn standalone_attachment_without_multipart_body_does_not_claim_legacy_parity() {
    let raw=b"From: sender@example.invalid\r\nSubject: fixture\r\nContent-Type: application/octet-stream\r\nContent-Disposition: attachment; filename=fixture.bin\r\n\r\nfictional bytes\r\n";
    assert!(project_observation(
        "email:fixture",
        GmailImapObservation {
            uid_validity: 42,
            initial: true,
            messages: vec![RawGmailMessage {
                uid: 21,
                rfc822: raw.to_vec()
            }],
            candidate_cursor: Some("42:21".into())
        },
        1730000000.0
    )
    .is_err());
}
