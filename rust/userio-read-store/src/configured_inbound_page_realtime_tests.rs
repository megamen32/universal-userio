use super::*;

#[test]
fn actual_matrix_complete_rows_room_identity_and_opaque_cursor() {
    let mut db = fixture();
    db.execute_batch("ALTER TABLE provider_accounts ADD COLUMN display_name TEXT;
        INSERT INTO provider_accounts(user_id,id,provider,enabled,can_read,credential_ref,display_name) VALUES('owner','matrix:0000000000000000000000000001','matrix',1,1,'connector:fixture','@owner:fixture.invalid');").unwrap();
    let account = SelectedIngressAccount::Matrix {
        account_ref: "matrix:0000000000000000000000000001",
        credential_ref: "connector:fixture",
        own_user: "@owner:fixture.invalid",
    };
    let make = |id: &'static str,
                peer: &'static str,
                sender: &'static str,
                direction: &'static str| CompleteTextIngressRow {
        message: InboundMessageRow {
            message_id: id,
            peer_id: peer,
            sender,
            body: "  fixture  ",
            direction,
            received_at: 1.0,
            sender_is_bot: false,
            edited_at: None,
            provider_read: None,
            provider_reply_to: "",
            provider_thread_id: "",
            reconciliation: true,
            attachments_present: false,
        },
        sender_name: "",
        conversation_title: "",
        conversation_kind: "unknown",
        attachments: &[],
    };
    let rows = [
        make(
            "!one:fixture.invalid:$one",
            "!one:fixture.invalid",
            "@sender:fixture.invalid",
            "incoming",
        ),
        make(
            "!one:fixture.invalid:$two",
            "!one:fixture.invalid",
            "@owner:fixture.invalid",
            "outgoing",
        ),
        make(
            "!two:fixture.invalid:$three",
            "!two:fixture.invalid",
            "@sender:fixture.invalid",
            "incoming",
        ),
    ];
    let tx = db.transaction().unwrap();
    let receipt =
        stage_complete_text_rows(&tx, "owner", account, &rows, &mut || Ok(100.0)).unwrap();
    assert_eq!(receipt.counts(), (3, 0, 0));
    let rooms: Vec<(String, String, String)> = {
        let mut s=tx.prepare("SELECT peer_id,conversation_kind,route_id FROM conversations WHERE source='matrix:0000000000000000000000000001' ORDER BY peer_id").unwrap();
        s.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(
        rooms,
        vec![
            (
                "!one:fixture.invalid".into(),
                "unknown".into(),
                "matrix-read-only".into()
            ),
            (
                "!two:fixture.invalid".into(),
                "unknown".into(),
                "matrix-read-only".into()
            )
        ]
    );
    let cursor = prepare_cursor(
        &tx,
        "owner",
        account,
        SelectedPageCursor::Matrix {
            prior: None,
            candidate: Some("opaque:/+?=sync"),
        },
        &rows,
    )
    .unwrap();
    apply_cursor(&tx, "owner", cursor, 101.0).unwrap();
    tx.commit().unwrap();
    db.execute(
        "UPDATE conversations SET conversation_kind='group' WHERE peer_id='!one:fixture.invalid'",
        [],
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    assert!(stage_complete_text_rows(&tx, "owner", account, &rows, &mut || Ok(200.0)).is_ok());
    let kind: String = tx
        .query_row(
            "SELECT conversation_kind FROM conversations WHERE peer_id='!one:fixture.invalid'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(kind, "group");
    let wrong = make(
        "!other:fixture.invalid:$bad",
        "!one:fixture.invalid",
        "@sender:fixture.invalid",
        "incoming",
    );
    assert!(stage_complete_text_rows(&tx, "owner", account, &[wrong], &mut || Ok(200.0)).is_err());
    tx.rollback().unwrap();
}

#[test]
fn actual_sms_incoming_page_message_seen_cursor_and_unsupported_rollback() {
    use serde_json::json;
    use userio_core::sms_native_history::{observe_page, HistoryCursor};
    let mut db = fixture();
    db.execute_batch("CREATE TABLE legacy_default_account_enrollments(user_id TEXT,provider TEXT); INSERT INTO legacy_default_account_enrollments VALUES('owner','sms'); INSERT INTO provider_accounts(user_id,id,provider,enabled,can_read,credential_ref) VALUES('owner','sms','sms',1,1,'sms-native:default')").unwrap();
    // The existing fixture omits can_reply; actual selected SMS default
    // verifies it in the same writer.
    db.execute_batch(
        "ALTER TABLE provider_accounts ADD COLUMN can_reply INTEGER NOT NULL DEFAULT 1",
    )
    .unwrap();
    let mut wire = json!({"messages":[{"id":"sms-native:21","contact_number":"900","body":"  fictional  ","direction":"incoming","provider_read":true,"receivedAt":"1970-01-01T00:01:40Z"}],"next_after_id":21,"snapshot_id":22,"has_more":false,"pending_ids":[22]});
    let prior = HistoryCursor::from_existing_json(None).unwrap();
    let observed = observe_page(&prior, &wire, None).unwrap();
    let selection = observed.incoming_selection(None).unwrap();
    let input = &selection.rows[0];
    let row = CompleteTextIngressRow {
        message: InboundMessageRow {
            message_id: input.message_id,
            peer_id: input.sender,
            sender: input.sender,
            body: input.body,
            direction: "incoming",
            received_at: input.received_at,
            sender_is_bot: false,
            edited_at: None,
            provider_read: input.provider_read,
            provider_reply_to: "",
            provider_thread_id: "",
            reconciliation: input.reconciliation,
            attachments_present: false,
        },
        sender_name: "",
        conversation_title: "",
        conversation_kind: "direct",
        attachments: &[],
    };
    let rows = [row];
    let tx = db.transaction().unwrap();
    let cursor = prepare_cursor(
        &tx,
        "owner",
        SelectedIngressAccount::Sms,
        SelectedPageCursor::Sms {
            prior: None,
            page: &observed,
        },
        &rows,
    )
    .unwrap();
    let receipt = stage_complete_text_rows_with_sms(
        &tx,
        "owner",
        SelectedIngressAccount::Sms,
        &rows,
        &mut || Ok(101.0),
        Some(&selection.rows),
    )
    .unwrap();
    let cursor = apply_cursor(&tx, "owner", cursor, 101.0).unwrap();
    receipt
        .recheck(&tx, "owner", SelectedIngressAccount::Sms)
        .unwrap();
    verify_cursor_readback(&tx, "owner", &cursor).unwrap();
    tx.commit().unwrap();
    receipt
        .recheck(&db, "owner", SelectedIngressAccount::Sms)
        .unwrap();
    verify_cursor_readback(&db, "owner", &cursor).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT body,seen_at FROM messages WHERE message_id='sms-native:21'",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
        )
        .unwrap(),
        ("  fictional  ".into(), 100.0)
    );
    assert_eq!(
        db.query_row(
            "SELECT conversation_key,peer_id FROM conversations WHERE account_ref='sms'",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        )
        .unwrap(),
        ("sms:900".into(), "".into())
    );
    assert_eq!(
        db.query_row(
            "SELECT value FROM user_preferences WHERE key='source_cursor:sms-native-history:sms'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        selection.cursor
    );
    wire["messages"][0]["direction"] = json!("outgoing");
    wire["messages"][0]["id"] = json!("sms-native:22");
    wire["next_after_id"] = json!(22);
    wire["pending_ids"] = json!([]);
    let next_prior = HistoryCursor::from_existing_json(Some(selection.cursor.as_str())).unwrap();
    let unsupported = observe_page(&next_prior, &wire, None).unwrap();
    let tx = db.transaction().unwrap();
    assert!(prepare_cursor(
        &tx,
        "owner",
        SelectedIngressAccount::Sms,
        SelectedPageCursor::Sms {
            prior: Some(selection.cursor.as_str()),
            page: &unsupported
        },
        &[]
    )
    .is_err());
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row(
            "SELECT value FROM user_preferences WHERE key='source_cursor:sms-native-history:sms'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        selection.cursor
    );
}

#[test]
fn actual_sms_outgoing_history_receipt_candidate_and_conflict_preserve_cursor() {
    use serde_json::json;
    use userio_core::sms_native_history::{observe_page, HistoryCursor, SmsHistoryRow};
    fn complete<'a>(row: &SmsHistoryRow<'a>) -> CompleteTextIngressRow<'a> {
        CompleteTextIngressRow {
            message: InboundMessageRow {
                message_id: row.message_id,
                peer_id: row.sender,
                sender: row.sender,
                body: row.body,
                direction: row.direction,
                received_at: row.received_at,
                sender_is_bot: false,
                edited_at: None,
                provider_read: row.provider_read,
                provider_reply_to: "",
                provider_thread_id: "",
                reconciliation: row.reconciliation,
                attachments_present: false,
            },
            sender_name: "",
            conversation_title: "",
            conversation_kind: "direct",
            attachments: &[],
        }
    }
    let mut db = fixture();
    db.execute_batch("CREATE TABLE legacy_default_account_enrollments(user_id TEXT,provider TEXT); INSERT INTO legacy_default_account_enrollments VALUES('owner','sms'); INSERT INTO provider_accounts(user_id,id,provider,enabled,can_read,credential_ref) VALUES('owner','sms','sms',1,1,'sms-native:default'); ALTER TABLE provider_accounts ADD COLUMN can_reply INTEGER NOT NULL DEFAULT 1").unwrap();
    let mut prior = None;
    for (body, after, more, at) in [("answer", 21, true, 101.), (" answer ", 22, false, 102.)] {
        let history = HistoryCursor::from_existing_json(prior.as_deref()).unwrap();
        let wire = json!({"messages":[{"id":"sms-native:21","contact_number":"900","body":body,"direction":"outgoing","receipt_id":"fixture-original","receivedAt":"1970-01-01T00:01:40Z"}],"next_after_id":after,"snapshot_id":22,"has_more":more,"pending_ids":[21]});
        let observed = observe_page(&history, &wire, None).unwrap();
        let selected = observed.ordinary_selection(prior.as_deref()).unwrap();
        let rows = [complete(&selected.rows[0])];
        let tx = db.transaction().unwrap();
        let cursor = prepare_cursor(
            &tx,
            "owner",
            SelectedIngressAccount::Sms,
            SelectedPageCursor::Sms {
                prior: prior.as_deref(),
                page: &observed,
            },
            &rows,
        )
        .unwrap();
        let evidence = stage_complete_text_rows_with_sms(
            &tx,
            "owner",
            SelectedIngressAccount::Sms,
            &rows,
            &mut || Ok(at),
            Some(&selected.rows),
        )
        .unwrap();
        let cursor = apply_cursor(&tx, "owner", cursor, at).unwrap();
        evidence
            .recheck(&tx, "owner", SelectedIngressAccount::Sms)
            .unwrap();
        verify_cursor_readback(&tx, "owner", &cursor).unwrap();
        tx.commit().unwrap();
        evidence
            .recheck(&db, "owner", SelectedIngressAccount::Sms)
            .unwrap();
        verify_cursor_readback(&db, "owner", &cursor).unwrap();
        prior = Some(selected.cursor);
    }
    assert_eq!(
        db.query_row(
            "SELECT body,direction,outbox_receipt FROM messages WHERE message_id='sms-native:21'",
            [],
            |r| Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?
            ))
        )
        .unwrap(),
        (
            " answer ".into(),
            "outgoing".into(),
            "fixture-original".into()
        )
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM workspace_events WHERE source='sms'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    let history = HistoryCursor::from_existing_json(prior.as_deref()).unwrap();
    let observed=observe_page(&history,&json!({"messages":[{"id":"sms-native:21","contact_number":"900","body":" answer ","direction":"outgoing","receipt_id":"conflicting","receivedAt":"1970-01-01T00:01:40Z"}],"next_after_id":23,"snapshot_id":23,"has_more":false,"pending_ids":[]}),None).unwrap();
    let selected = observed.ordinary_selection(prior.as_deref()).unwrap();
    let rows = [complete(&selected.rows[0])];
    let tx = db.transaction().unwrap();
    assert!(stage_complete_text_rows_with_sms(
        &tx,
        "owner",
        SelectedIngressAccount::Sms,
        &rows,
        &mut || Ok(103.),
        Some(&selected.rows)
    )
    .is_err());
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row(
            "SELECT value FROM user_preferences WHERE key='source_cursor:sms-native-history:sms'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        prior.unwrap()
    );
    assert_eq!(
        db.query_row(
            "SELECT outbox_receipt FROM messages WHERE message_id='sms-native:21'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "fixture-original"
    );
}
