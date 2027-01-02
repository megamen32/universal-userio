use super::*;

fn voice_frame(handle: Value, cursor: &str) -> Value {
    json!({"route_id":"telegram","account_id":"telegram:fixture","event":{
        "event_type":"new_message","cursor":cursor,"message":{"id":32,"peer_id":88,
        "message":"","date":"2024-01-02T03:04:05+00:00","outgoing":false,"sender_id":88,
        "media":{"kind":"voice","media_handle":handle,"mime_type":"audio/ogg"}}}})
}

#[test]
fn admitted_voice_message_and_retry_are_atomic_and_opaque() {
    let mut db = fixture();
    let frame = voice_frame(json!("synthetic-private-handle"), "00123");
    let input = project_passive_incoming(&frame, 1730000000.0).unwrap();
    assert_eq!(input.body, "[Voice message]");
    assert_eq!(input.attachments.len(), 1);
    assert_eq!(input.attachments[0].kind, "voice");
    for (account, fail_guard) in [("telegram:other", false), ("telegram:fixture", true)] {
        let mut tx = db.transaction().unwrap();
        assert!(stage_passive(
            &mut tx,
            "fixture-owner",
            account,
            &input,
            1730000000.0,
            |_| if fail_guard {
                Err(Error::Scope)
            } else {
                Ok(())
            }
        )
        .is_err());
        assert_eq!(
            tx.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
        assert!(!tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='voice_transcription_retries')", [], |r|r.get::<_,bool>(0)).unwrap());
        tx.rollback().unwrap();
    }
    let mut tx = db.transaction().unwrap();
    let staged = stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        &input,
        1730000000.0,
        |_| Ok(()),
    )
    .unwrap();
    tx.commit().unwrap();
    staged.verify(&db).unwrap();
    assert_eq!(staged.response()["accepted"], true);
    assert!(!staged
        .response()
        .to_string()
        .contains("synthetic-private-handle"));
    let (body,kind,mime,status,raw_ref):(String,String,String,String,Option<String>) = db.query_row(
        "SELECT m.body,a.kind,a.content_type,a.transcription_status,a.provider_ref FROM messages m JOIN message_attachments a ON a.user_id=m.user_id AND a.source=m.source AND a.message_id=m.message_id", [],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap();
    assert_eq!(
        (
            body.as_str(),
            kind.as_str(),
            mime.as_str(),
            status.as_str(),
            raw_ref
        ),
        ("[Voice message]", "voice", "audio/ogg", "retryable", None)
    );
    let (key, entry, payload, attempts): (String, String, String, i64) = db
        .query_row(
            "SELECT retry_key,entry_json,payload_json,attempts FROM voice_transcription_retries",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(key, "fixture-owner|telegram:fixture|88:32");
    assert_eq!(
        serde_json::from_str::<Value>(&entry).unwrap(),
        json!({"user_id":"fixture-owner","account_ref":"telegram:fixture"})
    );
    assert_eq!(
        serde_json::from_str::<Value>(&payload).unwrap()["event"]["message"]["media"]
            ["media_handle"],
        "synthetic-private-handle"
    );
    assert_eq!(attempts, 0);
    db.execute(
        "UPDATE voice_transcription_retries SET attempts=3,next_attempt=1730000100.0",
        [],
    )
    .unwrap();
    let duplicate = project_passive_incoming(
        &voice_frame(json!("synthetic-private-handle"), "00124"),
        1730000001.0,
    )
    .unwrap();
    let mut tx = db.transaction().unwrap();
    let staged = stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        &duplicate,
        1730000001.0,
        |_| Ok(()),
    )
    .unwrap();
    tx.commit().unwrap();
    staged.verify(&db).unwrap();
    assert_eq!(staged.response()["accepted"], false);
    assert_eq!(
        db.query_row(
            "SELECT attempts FROM voice_transcription_retries",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        3
    );
    let mismatch = project_passive_incoming(
        &voice_frame(json!("different-handle"), "00125"),
        1730000002.0,
    )
    .unwrap();
    let mut tx = db.transaction().unwrap();
    assert!(stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        &mismatch,
        1730000002.0,
        |_| Ok(())
    )
    .is_err());
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM voice_transcription_retries",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    // A previous consumer may have completed the exact stored voice. Replay must not erase it or enqueue it again.
    db.execute_batch("DELETE FROM voice_transcription_retries; UPDATE messages SET body='[Voice message]' || char(10) || 'synthetic transcript'; UPDATE message_attachments SET transcript='synthetic transcript',transcription_status='completed'").unwrap();
    let mut tx = db.transaction().unwrap();
    let staged = stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        &duplicate,
        1730000003.0,
        |_| Ok(()),
    )
    .unwrap();
    tx.commit().unwrap();
    staged.verify(&db).unwrap();
    assert_eq!(staged.response()["accepted"], false);
    assert_eq!(
        db.query_row("SELECT body FROM messages", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "[Voice message]\nsynthetic transcript"
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM voice_transcription_retries",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn completed_voice_duplicate_requires_exact_legacy_transcript_truncation() {
    let mut db = fixture();
    let input = project_passive_incoming(
        &voice_frame(json!("synthetic-private-handle"), "00123"),
        1730000000.0,
    )
    .unwrap();
    let mut tx = db.transaction().unwrap();
    stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        &input,
        1730000000.0,
        |_| Ok(()),
    )
    .unwrap();
    tx.commit().unwrap();
    // The existing Python consumer stores the first 32000 Unicode characters
    // of the transcript in the attachment and the complete text in the body.
    db.execute_batch("DELETE FROM voice_transcription_retries; UPDATE message_attachments SET transcription_status='completed'").unwrap();
    let shown = "é界🙂".repeat(10667);
    let body = format!("[Voice message]\n{shown}");
    let expected = shown.chars().take(32000).collect::<String>();
    for (transcript, accept) in [("é界".to_owned(), false), (expected, true)] {
        db.execute("UPDATE messages SET body=?1", [&body]).unwrap();
        db.execute(
            "UPDATE message_attachments SET transcript=?1",
            [&transcript],
        )
        .unwrap();
        let mut tx = db.transaction().unwrap();
        let staged = stage_passive(
            &mut tx,
            "fixture-owner",
            "telegram:fixture",
            &input,
            1730000001.0,
            |_| Ok(()),
        );
        if accept {
            let staged = staged.unwrap();
            tx.commit().unwrap();
            staged.verify(&db).unwrap();
            assert_eq!(staged.response()["accepted"], false);
        } else {
            assert!(matches!(staged, Err(Error::Conflict)));
            tx.rollback().unwrap();
        }
        assert_eq!(
            db.query_row("SELECT body FROM messages", [], |r| r.get::<_, String>(0))
                .unwrap(),
            body
        );
        assert_eq!(
            db.query_row("SELECT transcript FROM message_attachments", [], |r| r
                .get::<_, String>(
                0
            ))
            .unwrap(),
            transcript
        );
        assert_eq!(
            db.query_row(
                "SELECT COUNT(*) FROM voice_transcription_retries",
                [],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            0
        );
    }
}

#[test]
fn malformed_voice_handle_is_not_silently_admitted_as_plain_text() {
    for handle in [Value::Null, json!(""), json!(42), json!("x".repeat(513))] {
        assert!(project_passive_incoming(&voice_frame(handle, "00123"), 1730000000.0).is_err());
    }
}
