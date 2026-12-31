use super::*;

#[test]
fn actual_modern_gmail_first_contact_empty_peer_and_refuses_foreign_alias() {
    let mut db = fixture();
    db.execute_batch("INSERT INTO provider_accounts VALUES('owner','email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa','email',1,1,'connector:fixture');").unwrap();
    let tx = db.transaction().unwrap();
    let account = SelectedIngressAccount::Gmail {
        account_ref: "email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        credential_ref: "connector:fixture",
    };
    let mut mail = row("email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa:1:2", true);
    mail.message.peer_id = "Alice@example.test";
    mail.message.sender = "Alice@example.test";
    tx.execute(
        "INSERT INTO contact_address_aliases VALUES('owner','alice@example.test','c')",
        [],
    )
    .unwrap();
    assert!(stage_complete_text_rows(&tx, "owner", account, &[mail], &mut || Ok(10.0)).is_err());
    tx.execute("DELETE FROM contact_address_aliases", [])
        .unwrap();
    let mut mail = row("email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa:1:2", true);
    mail.message.peer_id = "Alice@example.test";
    mail.message.sender = "Alice@example.test";
    stage_complete_text_rows(&tx, "owner", account, &[mail], &mut || Ok(10.0)).unwrap();
    assert_eq!(tx.query_row("SELECT route_id,identity_id,peer_id FROM conversations WHERE source='email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa'",[],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?,r.get::<_,String>(2)?))).unwrap(),("email-read-only".to_owned(),None,String::new()));
    tx.rollback().unwrap();
}

#[test]
fn actual_max_attachment_metadata_replace_replay_and_stale_delete() {
    let mut db = fixture();
    let tx = db.transaction().unwrap();
    let first = [
        MaxIngressAttachment {
            kind: "photo",
            content_type: None,
            filename: None,
            size: Some(42),
            src: None,
            attachment_id: Some("7"),
        },
        MaxIngressAttachment {
            kind: "file",
            content_type: Some("text/plain"),
            filename: Some("a.txt"),
            size: None,
            src: None,
            attachment_id: Some("8"),
        },
    ];
    let mut message = row("max:10|20:30", true);
    message.message.attachments_present = true;
    message.attachments = &first;
    stage_complete_text_rows(&tx, "owner", account(), &[message], &mut || Ok(10.0)).unwrap();
    let observed: (i64, String, String, String) = tx
        .query_row(
            "SELECT rowid,filename,content_type,provider_ref FROM message_attachments WHERE idx=0",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        (&observed.1, &observed.2, &observed.3),
        (
            &"attachment-0".to_owned(),
            &"application/octet-stream".to_owned(),
            &"{'chat_id': '20', 'message_id': '30'}".to_owned()
        )
    );
    let mut replay = row("max:10|20:30", true);
    replay.message.attachments_present = true;
    replay.attachments = &first;
    stage_complete_text_rows(&tx, "owner", account(), &[replay], &mut || Ok(20.0)).unwrap();
    assert_eq!(
        tx.query_row(
            "SELECT rowid FROM message_attachments WHERE idx=0",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        observed.0
    );
    let next = [MaxIngressAttachment {
        kind: "photo",
        content_type: Some("image/jpeg"),
        filename: Some("new.jpg"),
        size: Some(42),
        src: None,
        attachment_id: Some("7"),
    }];
    let mut change = row("max:10|20:30", true);
    change.message.attachments_present = true;
    change.attachments = &next;
    stage_complete_text_rows(&tx, "owner", account(), &[change], &mut || Ok(30.0)).unwrap();
    assert_eq!(
        tx.query_row("SELECT filename FROM message_attachments", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "new.jpg"
    );
    assert_eq!(
        tx.query_row("SELECT COUNT(*) FROM message_attachments", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM message_attachments", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[test]
fn actual_gmail_empty_initial_epoch_then_next_uid_and_stale_refusal() {
    let mut db = fixture();
    db.execute("INSERT INTO provider_accounts VALUES('owner','email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa','email',1,1,'connector:fixture')",[]).unwrap();
    let tx = db.transaction().unwrap();
    let account = SelectedIngressAccount::Gmail {
        account_ref: "email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        credential_ref: "connector:fixture",
    };
    let empty = prepare_cursor(
        &tx,
        "owner",
        account,
        SelectedPageCursor::GmailEmptyInitial {
            prior: None,
            candidate: "42:0",
        },
        &[],
    )
    .unwrap();
    let receipt = apply_cursor(&tx, "owner", empty, 10.0).unwrap();
    assert_eq!(receipt.value.as_deref(), Some("42:0"));
    assert!(prepare_cursor(
        &tx,
        "owner",
        account,
        SelectedPageCursor::GmailEmptyInitial {
            prior: Some("42:0"),
            candidate: "42:0"
        },
        &[]
    )
    .is_err());
    assert!(prepare_cursor(
        &tx,
        "owner",
        account,
        SelectedPageCursor::Gmail {
            prior: Some("42:0"),
            candidate: Some("42:0")
        },
        &[]
    )
    .is_err());
    let mut mail = row("email:aaaaaaaaaaaaaaaaaaaaaaaaaaaa:42:1", false);
    mail.message.peer_id = "alice@example.test";
    mail.message.sender = "alice@example.test";
    let next = prepare_cursor(
        &tx,
        "owner",
        account,
        SelectedPageCursor::Gmail {
            prior: Some("42:0"),
            candidate: Some("42:1"),
        },
        &[mail],
    )
    .unwrap();
    assert_eq!(
        apply_cursor(&tx, "owner", next, 20.0)
            .unwrap()
            .value
            .as_deref(),
        Some("42:1")
    );
    let reset = prepare_cursor(
        &tx,
        "owner",
        account,
        SelectedPageCursor::GmailEmptyInitial {
            prior: Some("42:1"),
            candidate: "43:0",
        },
        &[],
    )
    .unwrap();
    assert_eq!(
        apply_cursor(&tx, "owner", reset, 30.0)
            .unwrap()
            .value
            .as_deref(),
        Some("43:0")
    );
    tx.rollback().unwrap();
}

#[test]
fn actual_vk_personal_text_page_and_exact_peer_cursor() {
    let mut db = fixture();
    db.execute("INSERT INTO main.provider_accounts(user_id,id,provider,enabled,can_read,credential_ref) VALUES('owner','vk:42','vk',1,1,'connector:fixture')",[]).unwrap();
    let account = SelectedIngressAccount::Vk {
        account_ref: "vk:42",
        credential_ref: "connector:fixture",
        peer_id: "111",
    };
    let rows = [
        CompleteTextIngressRow {
            message: InboundMessageRow {
                message_id: "vk:42|111:11",
                peer_id: "111",
                sender: "111",
                body: "  fiction  ",
                direction: "incoming",
                received_at: 1001.,
                sender_is_bot: false,
                edited_at: None,
                provider_read: Some(true),
                provider_reply_to: "",
                provider_thread_id: "",
                reconciliation: true,
                attachments_present: false,
            },
            sender_name: "Fixture",
            conversation_title: "Fixture",
            conversation_kind: "direct",
            attachments: &[],
        },
        CompleteTextIngressRow {
            message: InboundMessageRow {
                message_id: "vk:42|111:12",
                peer_id: "111",
                sender: "42",
                body: "answer",
                direction: "outgoing",
                received_at: 1002.,
                sender_is_bot: false,
                edited_at: None,
                provider_read: None,
                provider_reply_to: "",
                provider_thread_id: "",
                reconciliation: true,
                attachments_present: false,
            },
            sender_name: "",
            conversation_title: "Fixture",
            conversation_kind: "direct",
            attachments: &[],
        },
    ];
    let tx = db.transaction().unwrap();
    assert!(prepare_cursor(
        &tx,
        "owner",
        account,
        SelectedPageCursor::Vk {
            prior: None,
            candidate: 13
        },
        &rows
    )
    .is_err());
    let cursor = prepare_cursor(
        &tx,
        "owner",
        account,
        SelectedPageCursor::Vk {
            prior: None,
            candidate: 12,
        },
        &rows,
    )
    .unwrap();
    let staged = stage_complete_text_rows(&tx, "owner", account, &rows, &mut || Ok(1100.)).unwrap();
    let cursor = apply_cursor(&tx, "owner", cursor, 1100.).unwrap();
    staged.recheck(&tx, "owner", account).unwrap();
    verify_cursor_readback(&tx, "owner", &cursor).unwrap();
    tx.commit().unwrap();
    staged.recheck(&db, "owner", account).unwrap();
    verify_cursor_readback(&db, "owner", &cursor).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT conversation_key FROM conversations WHERE account_ref='vk:42'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "vk:vk:42:111"
    );
    assert_eq!(
        db.query_row(
            "SELECT value FROM user_preferences WHERE key='vk-personal:message-cursor:vk:42:111'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "12"
    );
}

#[test]
fn actual_vk_attachment_metadata_upsert_and_durable_readback() {
    let mut db = fixture();
    db.execute("INSERT INTO main.provider_accounts(user_id,id,provider,enabled,can_read,credential_ref) VALUES('owner','vk:42','vk',1,1,'connector:fixture')",[]).unwrap();
    let account = SelectedIngressAccount::Vk {
        account_ref: "vk:42",
        credential_ref: "connector:fixture",
        peer_id: "111",
    };
    let attachments = [
        MaxIngressAttachment {
            kind: "image",
            content_type: Some("image/jpeg"),
            filename: Some("photo-2.jpg"),
            size: None,
            src: Some("https://fixture.userapi.com/large.jpg"),
            attachment_id: Some("photo-7_2_synthetic_key"),
        },
        MaxIngressAttachment {
            kind: "doc",
            content_type: Some("application/pdf"),
            filename: Some("fixture.pdf"),
            size: Some(123),
            src: Some("https://fixture.vk.com/file.pdf"),
            attachment_id: Some("doc111_3"),
        },
    ];
    let rows = [CompleteTextIngressRow {
        message: InboundMessageRow {
            message_id: "vk:42|111:21",
            peer_id: "111",
            sender: "111",
            body: "[Вложение VK]",
            direction: "incoming",
            received_at: 1001.,
            sender_is_bot: false,
            edited_at: None,
            provider_read: None,
            provider_reply_to: "",
            provider_thread_id: "",
            reconciliation: true,
            attachments_present: true,
        },
        sender_name: "Fixture",
        conversation_title: "Fixture",
        conversation_kind: "direct",
        attachments: &attachments,
    }];
    let tx = db.transaction().unwrap();
    let cursor = prepare_cursor(
        &tx,
        "owner",
        account,
        SelectedPageCursor::Vk {
            prior: None,
            candidate: 21,
        },
        &rows,
    )
    .unwrap();
    let staged = stage_complete_text_rows(&tx, "owner", account, &rows, &mut || Ok(1100.)).unwrap();
    let cursor = apply_cursor(&tx, "owner", cursor, 1100.).unwrap();
    staged.recheck(&tx, "owner", account).unwrap();
    tx.commit().unwrap();
    staged.recheck(&db, "owner", account).unwrap();
    verify_cursor_readback(&db, "owner", &cursor).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT provider_ref FROM message_attachments WHERE source='vk' AND idx=0",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "photo-7_2_synthetic_key"
    );
    assert_eq!(
        db.query_row(
            "SELECT provider_ref FROM message_attachments WHERE source='vk' AND idx=1",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "doc111_3"
    );
}

#[test]
fn actual_yandex_catalog_same_tx_and_initial_backfill_control_timestamp() {
    let mut db = fixture();
    db.execute("INSERT INTO main.provider_accounts(user_id,id,provider,enabled,can_read,credential_ref) VALUES('owner','yandex:123','yandex',1,1,'connector:fixture')",[]).unwrap();
    let account = SelectedIngressAccount::Yandex {
        account_ref: "yandex:123",
        credential_ref: "connector:fixture",
        peer_id: "0/0/fixture-room",
        own_guid: "fixture-self",
    };
    let rows = [
        CompleteTextIngressRow {
            message: InboundMessageRow {
                message_id: "yandex:123|0/0/fixture-room:1700000000000010",
                peer_id: "0/0/fixture-room",
                sender: "fixture-self",
                body: "answer",
                direction: "outgoing",
                received_at: 1700000000000010u64 as f64 / 1_000_000.,
                sender_is_bot: false,
                edited_at: None,
                provider_read: None,
                provider_reply_to: "",
                provider_thread_id: "",
                reconciliation: true,
                attachments_present: false,
            },
            sender_name: "Fixture Self",
            conversation_title: "Fixture Group",
            conversation_kind: "group",
            attachments: &[],
        },
        CompleteTextIngressRow {
            message: InboundMessageRow {
                message_id: "yandex:123|0/0/fixture-room:1700000000000009",
                peer_id: "0/0/fixture-room",
                sender: "fixture-other",
                body: "hello",
                direction: "incoming",
                received_at: 1700000000000009u64 as f64 / 1_000_000.,
                sender_is_bot: false,
                edited_at: None,
                provider_read: None,
                provider_reply_to: "",
                provider_thread_id: "",
                reconciliation: true,
                attachments_present: false,
            },
            sender_name: "Fixture Other",
            conversation_title: "Fixture Group",
            conversation_kind: "group",
            attachments: &[],
        },
    ];
    let raw = [1700000000000010, 1700000000000009, 1700000000000008];
    let tx = db.transaction().unwrap();
    assert!(prepare_cursor(
        &tx,
        "owner",
        account,
        SelectedPageCursor::YandexCatalog {
            prior: None,
            timestamps: &raw[1..]
        },
        &rows
    )
    .is_err());
    let cursor = prepare_cursor(
        &tx,
        "owner",
        account,
        SelectedPageCursor::YandexCatalog {
            prior: None,
            timestamps: &raw,
        },
        &rows,
    )
    .unwrap();
    let page = stage_complete_text_rows(&tx, "owner", account, &rows, &mut || Ok(1100.)).unwrap();
    let cursor = apply_cursor(&tx, "owner", cursor, 1100.).unwrap();
    page.recheck(&tx, "owner", account).unwrap();
    verify_cursor_readback(&tx, "owner", &cursor).unwrap();
    tx.commit().unwrap();
    page.recheck(&db, "owner", account).unwrap();
    verify_cursor_readback(&db, "owner", &cursor).unwrap();
    assert_eq!(db.query_row("SELECT value FROM user_preferences WHERE key='yandex:backfill:yandex:123:0/0/fixture-room'",[],|r|r.get::<_,String>(0)).unwrap(),"1700000000000008");
    assert_eq!(
        db.query_row(
            "SELECT conversation_key FROM conversations WHERE account_ref='yandex:123'",
            [],
            |r| r.get::<_, String>(0)
        )
        .unwrap(),
        "yandex:yandex:123:0/0/fixture-room"
    );
    assert_eq!(
        db.query_row(
            "SELECT COUNT(*) FROM user_preferences WHERE key='yandex:sync-ready:yandex:123'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
    let tx = db.transaction().unwrap();
    let prior = Some("1700000000000008");
    let next = prepare_cursor(
        &tx,
        "owner",
        account,
        SelectedPageCursor::YandexCatalog {
            prior,
            timestamps: &raw,
        },
        &rows,
    )
    .unwrap();
    let next = apply_cursor(&tx, "owner", next, 1200.).unwrap();
    assert!(!next.changed);
    tx.rollback().unwrap();
}
