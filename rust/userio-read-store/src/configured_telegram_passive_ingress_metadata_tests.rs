use super::*;

#[test]
fn actual_passive_attachment_metadata_replay_summary_and_rollback() {
    fn attachment(filename: Option<&str>) -> PassiveTelegramIncoming {
        project_passive_incoming(&json!({"route_id":"telegram","account_id":"telegram:fixture","message":{"schema":"universal.inbox.message.v1","source":"telegram","message_id":"telegram:fixture|88:31","sender":"88","peer_id":"88","body":"","direction":"incoming","attachments":[{"kind":"photo","content_type":"image/jpeg","filename":filename,"provider_media_id":"photo:123"},null,{"kind":"doc","filename":"fixture.txt","size":"42","provider_media_id":"document:-456"}]}}),1730000000.0).unwrap()
    }
    let mut db = fixture();
    let input = attachment(None);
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
    assert_eq!(staged.response()["accepted"], true);
    tx.commit().unwrap();
    staged.verify(&db).unwrap();
    let cid = staged.response()["conversation_id"]
        .as_str()
        .unwrap()
        .to_owned();
    db.execute(
        "INSERT INTO conversation_summaries VALUES('fixture-owner',?1,99)",
        params![cid],
    )
    .unwrap();
    let changed = attachment(Some("updated.jpg"));
    let mut tx = db.transaction().unwrap();
    assert!(stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        &changed,
        1730000001.0,
        |_| Err(Error::Scope)
    )
    .is_err());
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row(
            "SELECT filename FROM message_attachments WHERE idx=0",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "attachment-0"
    );
    let mut tx = db.transaction().unwrap();
    let staged = stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        &changed,
        1730000001.0,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(staged.response()["accepted"], false);
    tx.commit().unwrap();
    staged.verify(&db).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT filename FROM message_attachments WHERE idx=0",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "updated.jpg"
    );
    assert_eq!(
        db.query_row(
            "SELECT size FROM message_attachments WHERE idx=2",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        42
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM conversation_summaries", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn actual_passive_profile_contact_rollback_replay_and_explicit_precedence() {
    fn profile(name: &str, first: &str) -> PassiveTelegramIncoming {
        project_passive_incoming(&json!({"route_id":"telegram","account_id":"telegram:fixture","message":{"schema":"universal.inbox.message.v1","source":"telegram","message_id":"telegram:fixture|88:31","sender":"88","sender_name":name,"peer_id":"88","body":"synthetic profile","direction":"incoming","peer_profile":{"first_name":first,"unknown":"ignored"}}}),1730000000.0).unwrap()
    }
    let mut db = fixture();
    let input = profile("Remote name", "Fictional");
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
    let changed = profile("Updated remote", "Updated fictional");
    let mut tx = db.transaction().unwrap();
    assert!(stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        &changed,
        1730000001.0,
        |_| Err(Error::Scope)
    )
    .is_err());
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row("SELECT first_name FROM search_profiles", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "Fictional"
    );
    db.execute("UPDATE contact_names SET name='Pinned',is_explicit=1", [])
        .unwrap();
    let mut tx = db.transaction().unwrap();
    let staged = stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        &changed,
        1730000002.0,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(staged.response()["accepted"], false);
    tx.commit().unwrap();
    staged.verify(&db).unwrap();
    assert_eq!(
        db.query_row("SELECT first_name FROM search_profiles", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "Updated fictional"
    );
    assert_eq!(
        db.query_row("SELECT name FROM contact_names", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "Pinned"
    );
}

#[test]
fn actual_passive_direct_provider_edit_and_late_original_receipt() {
    fn payload(body: &str, edited: Option<f64>) -> PassiveTelegramIncoming {
        project_passive_incoming(&json!({"route_id":"telegram","account_id":"telegram:fixture","message":{"schema":"universal.inbox.message.v1","source":"telegram","message_id":"telegram:fixture|88:31","sender":"88","peer_id":"88","body":body,"direction":"incoming","received_at":1730000000.0,"edited_at":edited}}),1730000015.0).unwrap()
    }
    let mut db = fixture();
    for (body, edited, now, accepted) in [
        ("original", None, 1730000001.0, true),
        ("edited", Some(1730000010.0), 1730000011.0, false),
        ("edited", Some(1730000010.0), 1730000012.0, false),
        ("original", None, 1730000013.0, false),
    ] {
        let input = payload(body, edited);
        let mut tx = db.transaction().unwrap();
        let staged = stage_passive(
            &mut tx,
            "fixture-owner",
            "telegram:fixture",
            &input,
            now,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(staged.response()["accepted"], accepted);
        tx.commit().unwrap();
        staged.verify(&db).unwrap();
    }
    assert_eq!(
        db.query_row("SELECT body,received_at,edited_at FROM messages", [], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, f64>(1)?,
                r.get::<_, f64>(2)?,
            ))
        })
        .unwrap(),
        ("edited".into(), 1730000000.0, 1730000010.0)
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM workspace_events", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}
