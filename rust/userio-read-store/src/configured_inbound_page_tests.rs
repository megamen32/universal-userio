use super::*;
use rusqlite::Connection;
fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,enabled INTEGER,can_read INTEGER,credential_ref TEXT,PRIMARY KEY(user_id,id));INSERT INTO provider_accounts VALUES('owner','max:10','max',1,1,'connector:fixture');CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,conversation_key TEXT,sender TEXT,updated_at REAL,route_id TEXT,identity_id TEXT,response_mode TEXT,PRIMARY KEY(user_id,id));INSERT INTO conversations VALUES('owner','c','max','max:10','20','direct','max:max:10:20','old',1,'route','identity','approve');CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at REAL,sender_is_bot INTEGER,edited_at REAL,provider_read INTEGER,outbox_receipt TEXT,provider_reply_to TEXT,provider_thread_id TEXT,deleted_at REAL,seen_at REAL,PRIMARY KEY(user_id,source,message_id));CREATE TABLE conversation_summaries(user_id TEXT,conversation_id TEXT,through_message_rowid INTEGER);CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,eligible INTEGER,reconciled INTEGER,queued_at REAL,UNIQUE(user_id,source,message_id));CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,PRIMARY KEY(user_id,conversation_kind));CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,PRIMARY KEY(user_id,conversation_id));CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,PRIMARY KEY(user_id,conversation_id));CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,PRIMARY KEY(user_id,old_id));CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key));CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT NOT NULL,content_type TEXT NOT NULL,filename TEXT NOT NULL,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,PRIMARY KEY(user_id,source,message_id,idx));CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,updated_at REAL,is_explicit INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(user_id,source,sender));CREATE TABLE identities(user_id TEXT,source TEXT,external_id TEXT,identity_id TEXT,PRIMARY KEY(user_id,source,external_id));CREATE TABLE reply_rules(user_id TEXT,identity_id TEXT,source TEXT,route_id TEXT,response_mode TEXT,PRIMARY KEY(user_id,identity_id,source));CREATE TABLE contact_address_aliases(user_id TEXT,address TEXT,conversation_id TEXT,PRIMARY KEY(user_id,address));INSERT INTO user_preferences VALUES('owner','max-personal:max:10:20','1',1);").unwrap();
    db
}
fn row<'a>(id: &'a str, reconciliation: bool) -> CompleteTextIngressRow<'a> {
    CompleteTextIngressRow {
        message: InboundMessageRow {
            message_id: id,
            peer_id: "20",
            sender: "sender",
            body: "fictional",
            direction: "incoming",
            received_at: 1.0,
            sender_is_bot: false,
            edited_at: None,
            provider_read: None,
            provider_reply_to: "",
            provider_thread_id: "",
            reconciliation,
            attachments_present: false,
        },
        sender_name: "",
        conversation_title: "",
        conversation_kind: "direct",
        attachments: &[],
    }
}
fn account() -> SelectedIngressAccount<'static> {
    SelectedIngressAccount::Max {
        account_ref: "max:10",
        credential_ref: "connector:fixture",
        peer_id: "20",
    }
}
#[test]
fn actual_complete_text_workspace_and_cursor_atomic_rollback() {
    let mut db = fixture();
    let tx = db.transaction().unwrap();
    let rows = [row("max:10|20:30", false), row("max:10|20:31", true)];
    let receipt =
        stage_complete_text_rows(&tx, "owner", account(), &rows, &mut || Ok(100.0)).unwrap();
    assert_eq!(receipt.counts(), (2, 0, 0));
    let event: Vec<(i64, i64)> = {
        let mut s = tx
            .prepare("SELECT eligible,reconciled FROM workspace_events ORDER BY seq")
            .unwrap();
        let rr = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        rr.collect::<Result<_, _>>().unwrap()
    };
    assert_eq!(event, vec![(1, 0), (0, 1)]);
    assert_eq!(
        tx.query_row("SELECT sender,updated_at FROM conversations", [], |r| Ok((
            r.get::<_, String>(0)?,
            r.get::<_, f64>(1)?
        )))
        .unwrap(),
        ("sender".to_owned(), 100.0)
    );
    let cursor = prepare_cursor(
        &tx,
        "owner",
        account(),
        SelectedPageCursor::Max {
            prior: Some("1"),
            candidate: Some(2),
        },
        &rows,
    )
    .unwrap();
    apply_cursor(&tx, "owner", cursor, 101.0).unwrap();
    assert_eq!(
        tx.query_row("SELECT value FROM user_preferences", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "2"
    );
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT value FROM user_preferences", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "1"
    );
}

#[test]
fn actual_complete_text_refuses_attachment_and_stale_cursor_without_advancement() {
    let mut db = fixture();
    db.execute(
        "INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename,transcript) VALUES('owner','max','max:10|20:30',0,'voice','audio/ogg','old.ogg','enriched')",
        [],
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    let rows = [row("max:10|20:30", false)];
    assert!(stage_complete_text_rows(&tx, "owner", account(), &rows, &mut || Ok(100.0)).is_err());
    assert!(prepare_cursor(
        &tx,
        "owner",
        account(),
        SelectedPageCursor::Max {
            prior: Some("wrong"),
            candidate: Some(2)
        },
        &rows
    )
    .is_err());
    assert_eq!(
        tx.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        tx.query_row("SELECT value FROM user_preferences", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "1"
    );
    tx.rollback().unwrap();
}

#[test]
fn actual_ordinary_body_placeholder_reconciliation_and_edit_readback() {
    let mut db = fixture();
    let tx = db.transaction().unwrap();
    let mut first = row("max:10|20:30", true);
    first.message.body = "[old placeholder]";
    stage_complete_text_rows(&tx, "owner", account(), &[first], &mut || Ok(10.0)).unwrap();
    let mut second = row("max:10|20:30", true);
    second.message.body = "  real text  ";
    stage_complete_text_rows(&tx, "owner", account(), &[second], &mut || Ok(20.0)).unwrap();
    assert_eq!(
        tx.query_row("SELECT body,edited_at FROM messages", [], |r| Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<f64>>(1)?
        )))
        .unwrap(),
        ("real text".to_owned(), None)
    );
    tx.execute(
        "INSERT INTO conversation_summaries VALUES('owner','c',1)",
        [],
    )
    .unwrap();
    let mut third = row("max:10|20:30", true);
    third.message.body = "edited text";
    stage_complete_text_rows(&tx, "owner", account(), &[third], &mut || Ok(30.0)).unwrap();
    assert_eq!(
        tx.query_row("SELECT body,edited_at FROM messages", [], |r| Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<f64>>(1)?
        )))
        .unwrap(),
        ("edited text".to_owned(), Some(30.0))
    );
    assert_eq!(
        tx.query_row("SELECT updated_at FROM conversations", [], |r| r
            .get::<_, f64>(0))
            .unwrap(),
        30.0
    );
    assert_eq!(
        tx.query_row("SELECT COUNT(*) FROM conversation_summaries", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    let mut fourth = row("max:10|20:30", true);
    fourth.message.body = "[later placeholder]";
    stage_complete_text_rows(&tx, "owner", account(), &[fourth], &mut || Ok(40.0)).unwrap();
    assert_eq!(
        tx.query_row("SELECT body FROM messages", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "edited text"
    );
    assert_eq!(
        tx.query_row("SELECT updated_at FROM conversations", [], |r| r
            .get::<_, f64>(0))
            .unwrap(),
        30.0
    );
    tx.rollback().unwrap();
}

#[test]
fn actual_first_contact_creates_exact_policy_and_replays_same_conversation() {
    let mut db = fixture();
    db.execute_batch("DELETE FROM conversations;INSERT INTO identities VALUES('owner','max','sender','identity-1');INSERT INTO reply_rules VALUES('owner','identity-1','max','stored-route','suggest');").unwrap();
    let tx = db.transaction().unwrap();
    let rows = [row("max:10|20:30", false)];
    stage_complete_text_rows(&tx, "owner", account(), &rows, &mut || Ok(10.0)).unwrap();
    let actual: (String, String, Option<String>, String) = tx
        .query_row(
            "SELECT id,route_id,identity_id,response_mode FROM conversations",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(actual.0, "conv_fb75bef35181a5d4011d5ad8");
    assert_eq!(
        (&actual.1, &actual.2, &actual.3),
        (
            &"stored-route".to_owned(),
            &Some("identity-1".to_owned()),
            &"suggest".to_owned()
        )
    );
    stage_complete_text_rows(&tx, "owner", account(), &rows, &mut || Ok(20.0)).unwrap();
    assert_eq!(
        tx.query_row("SELECT COUNT(*) FROM conversations", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        tx.query_row("SELECT id FROM conversations", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        actual.0
    );
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM conversations", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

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
fn actual_page_evidence_after_commit_detects_workspace_and_cursor_tamper() {
    let mut db = fixture();
    let tx = db.transaction().unwrap();
    let rows = [row("max:10|20:30", false)];
    let evidence =
        stage_complete_text_rows(&tx, "owner", account(), &rows, &mut || Ok(100.0)).unwrap();
    let cursor = prepare_cursor(
        &tx,
        "owner",
        account(),
        SelectedPageCursor::Max {
            prior: Some("1"),
            candidate: Some(2),
        },
        &rows,
    )
    .unwrap();
    let readback = apply_cursor(&tx, "owner", cursor, 101.0).unwrap();
    tx.commit().unwrap();
    assert!(db.is_autocommit());
    evidence.recheck(&db, "owner", account()).unwrap();
    cursor::verify_cursor_readback(&db, "owner", &readback).unwrap();
    db.execute("UPDATE workspace_events SET eligible=0", [])
        .unwrap();
    assert!(evidence.recheck(&db, "owner", account()).is_err());
    db.execute(
        "UPDATE user_preferences SET updated_at=102 WHERE key='max-personal:max:10:20'",
        [],
    )
    .unwrap();
    assert!(cursor::verify_cursor_readback(&db, "owner", &readback).is_err());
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
fn actual_existing_unknown_kind_promotes_then_workspace_and_replays() {
    let mut db = fixture();
    db.execute("UPDATE conversations SET conversation_kind='unknown'", [])
        .unwrap();
    let tx = db.transaction().unwrap();
    let rows = [row("max:10|20:30", false)];
    stage_complete_text_rows(&tx, "owner", account(), &rows, &mut || Ok(10.0)).unwrap();
    assert_eq!(
        tx.query_row("SELECT conversation_kind FROM conversations", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap(),
        "direct"
    );
    assert_eq!(
        tx.query_row("SELECT eligible FROM workspace_events", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    stage_complete_text_rows(&tx, "owner", account(), &rows, &mut || Ok(20.0)).unwrap();
    assert_eq!(
        tx.query_row("SELECT COUNT(*) FROM workspace_events", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    let mut conflicting = row("max:10|20:31", false);
    conflicting.conversation_kind = "group";
    assert!(
        stage_complete_text_rows(&tx, "owner", account(), &[conflicting], &mut || Ok(30.0))
            .is_err()
    );
    assert_eq!(
        tx.query_row("SELECT conversation_kind FROM conversations", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap(),
        "direct"
    );
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row("SELECT conversation_kind FROM conversations", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap(),
        "unknown"
    );
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, i64>(0))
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
fn actual_ordinary_listener_queue_acceptance_and_rollback() {
    let mut db=fixture();
    // Legacy delivery claims are not touched by the ordinary page producer.
    db.execute_batch("CREATE TABLE auto_reply_deliveries(user_id TEXT,state TEXT);INSERT INTO auto_reply_deliveries VALUES('owner','unknown')").unwrap();
    let tx=db.transaction().unwrap();
    let mut outgoing=row("max:10|20:32",false);
    outgoing.message.direction="outgoing";
    let rows=[row("max:10|20:30",false),row("max:10|20:31",true),outgoing];
    let actual=stage_complete_text_rows(&tx,"owner",account(),&rows,&mut ||Ok(100.0)).unwrap();
    assert_eq!(actual.counts().0,3);
    let read=|db:&Connection| -> Vec<String> {
        let mut stmt=db.prepare("SELECT message_id FROM post_ingress_listener_queue ORDER BY message_id").unwrap();
        let rows=stmt.query_map([],|r|r.get(0)).unwrap();
        rows.collect::<Result<_,_>>().unwrap()
    };
    assert_eq!(read(&tx),vec!["max:10|20:30".to_owned()]);
    stage_complete_text_rows(&tx,"owner",account(),&[row("max:10|20:30",false),row("max:10|20:31",false)],&mut ||Ok(101.0)).unwrap();
    tx.execute("INSERT INTO user_preferences VALUES('owner','ai_disabled_account:max:10','1',102)",[]).unwrap();
    stage_complete_text_rows(&tx,"owner",account(),&[row("max:10|20:33",false)],&mut ||Ok(103.0)).unwrap();
    assert_eq!(read(&tx),vec!["max:10|20:30".to_owned()]);
    assert_eq!(tx.query_row("SELECT state FROM auto_reply_deliveries",[],|r|r.get::<_,String>(0)).unwrap(),"unknown");
    tx.rollback().unwrap();
    assert_eq!(db.query_row("SELECT COUNT(*) FROM sqlite_schema WHERE name='post_ingress_listener_queue'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    assert_eq!(db.query_row("SELECT COUNT(*) FROM messages",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}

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
    use userio_core::sms_native_history::{HistoryCursor,observe_page};
    let mut db=fixture();
    db.execute_batch("CREATE TABLE legacy_default_account_enrollments(user_id TEXT,provider TEXT); INSERT INTO legacy_default_account_enrollments VALUES('owner','sms'); INSERT INTO provider_accounts(user_id,id,provider,enabled,can_read,credential_ref) VALUES('owner','sms','sms',1,1,'sms-native:default')").unwrap();
    // The existing fixture omits can_reply; actual selected SMS default
    // verifies it in the same writer.
    db.execute_batch("ALTER TABLE provider_accounts ADD COLUMN can_reply INTEGER NOT NULL DEFAULT 1").unwrap();
    let mut wire=json!({"messages":[{"id":"sms-native:21","contact_number":"900","body":"  fictional  ","direction":"incoming","provider_read":true,"receivedAt":"1970-01-01T00:01:40Z"}],"next_after_id":21,"snapshot_id":22,"has_more":false,"pending_ids":[22]});
    let prior=HistoryCursor::from_existing_json(None).unwrap();
    let observed=observe_page(&prior,&wire,None).unwrap();
    let selection=observed.incoming_selection(None).unwrap();
    let input=&selection.rows[0];
    let row=CompleteTextIngressRow{message:InboundMessageRow{message_id:input.message_id,peer_id:input.sender,sender:input.sender,body:input.body,direction:"incoming",received_at:input.received_at,sender_is_bot:false,edited_at:None,provider_read:input.provider_read,provider_reply_to:"",provider_thread_id:"",reconciliation:input.reconciliation,attachments_present:false},sender_name:"",conversation_title:"",conversation_kind:"direct",attachments:&[]};
    let rows=[row];
    let tx=db.transaction().unwrap();
    let cursor=prepare_cursor(&tx,"owner",SelectedIngressAccount::Sms,SelectedPageCursor::Sms{prior:None,page:&observed},&rows).unwrap();
    let receipt=stage_complete_text_rows_with_sms(&tx,"owner",SelectedIngressAccount::Sms,&rows,&mut ||Ok(101.0),Some(&selection.rows)).unwrap();
    let cursor=apply_cursor(&tx,"owner",cursor,101.0).unwrap();
    receipt.recheck(&tx,"owner",SelectedIngressAccount::Sms).unwrap();
    verify_cursor_readback(&tx,"owner",&cursor).unwrap();
    tx.commit().unwrap();
    receipt.recheck(&db,"owner",SelectedIngressAccount::Sms).unwrap();
    verify_cursor_readback(&db,"owner",&cursor).unwrap();
    assert_eq!(db.query_row("SELECT body,seen_at FROM messages WHERE message_id='sms-native:21'",[],|r|Ok((r.get::<_,String>(0)?,r.get::<_,f64>(1)?))).unwrap(),("  fictional  ".into(),100.0));
    assert_eq!(db.query_row("SELECT conversation_key,peer_id FROM conversations WHERE account_ref='sms'",[],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).unwrap(),("sms:900".into(),"".into()));
    assert_eq!(db.query_row("SELECT value FROM user_preferences WHERE key='source_cursor:sms-native-history:sms'",[],|r|r.get::<_,String>(0)).unwrap(),selection.cursor);
    wire["messages"][0]["direction"]=json!("outgoing");
    wire["messages"][0]["id"]=json!("sms-native:22");
    wire["next_after_id"]=json!(22);
    wire["pending_ids"]=json!([]);
    let next_prior=HistoryCursor::from_existing_json(Some(selection.cursor.as_str())).unwrap();
    let unsupported=observe_page(&next_prior,&wire,None).unwrap();
    let tx=db.transaction().unwrap();
    assert!(prepare_cursor(&tx,"owner",SelectedIngressAccount::Sms,SelectedPageCursor::Sms{prior:Some(selection.cursor.as_str()),page:&unsupported},&[]).is_err());
    tx.rollback().unwrap();
    assert_eq!(db.query_row("SELECT value FROM user_preferences WHERE key='source_cursor:sms-native-history:sms'",[],|r|r.get::<_,String>(0)).unwrap(),selection.cursor);
}

#[test]
fn actual_sms_outgoing_history_receipt_candidate_and_conflict_preserve_cursor(){
    use serde_json::json;
    use userio_core::sms_native_history::{HistoryCursor,observe_page,SmsHistoryRow};
    fn complete<'a>(row:&SmsHistoryRow<'a>)->CompleteTextIngressRow<'a>{
        CompleteTextIngressRow{message:InboundMessageRow{message_id:row.message_id,peer_id:row.sender,sender:row.sender,body:row.body,direction:row.direction,received_at:row.received_at,sender_is_bot:false,edited_at:None,provider_read:row.provider_read,provider_reply_to:"",provider_thread_id:"",reconciliation:row.reconciliation,attachments_present:false},sender_name:"",conversation_title:"",conversation_kind:"direct",attachments:&[]}
    }
    let mut db=fixture();
    db.execute_batch("CREATE TABLE legacy_default_account_enrollments(user_id TEXT,provider TEXT); INSERT INTO legacy_default_account_enrollments VALUES('owner','sms'); INSERT INTO provider_accounts(user_id,id,provider,enabled,can_read,credential_ref) VALUES('owner','sms','sms',1,1,'sms-native:default'); ALTER TABLE provider_accounts ADD COLUMN can_reply INTEGER NOT NULL DEFAULT 1").unwrap();
    let mut prior=None;
    for (body,after,more,at) in [("answer",21,true,101.),(" answer ",22,false,102.)]{
        let history=HistoryCursor::from_existing_json(prior.as_deref()).unwrap();
        let wire=json!({"messages":[{"id":"sms-native:21","contact_number":"900","body":body,"direction":"outgoing","receipt_id":"fixture-original","receivedAt":"1970-01-01T00:01:40Z"}],"next_after_id":after,"snapshot_id":22,"has_more":more,"pending_ids":[21]});
        let observed=observe_page(&history,&wire,None).unwrap();
        let selected=observed.ordinary_selection(prior.as_deref()).unwrap();
        let rows=[complete(&selected.rows[0])];
        let tx=db.transaction().unwrap();
        let cursor=prepare_cursor(&tx,"owner",SelectedIngressAccount::Sms,SelectedPageCursor::Sms{prior:prior.as_deref(),page:&observed},&rows).unwrap();
        let evidence=stage_complete_text_rows_with_sms(&tx,"owner",SelectedIngressAccount::Sms,&rows,&mut ||Ok(at),Some(&selected.rows)).unwrap();
        let cursor=apply_cursor(&tx,"owner",cursor,at).unwrap();
        evidence.recheck(&tx,"owner",SelectedIngressAccount::Sms).unwrap();
        verify_cursor_readback(&tx,"owner",&cursor).unwrap();
        tx.commit().unwrap();
        evidence.recheck(&db,"owner",SelectedIngressAccount::Sms).unwrap();
        verify_cursor_readback(&db,"owner",&cursor).unwrap();
        prior=Some(selected.cursor);
    }
    assert_eq!(db.query_row("SELECT body,direction,outbox_receipt FROM messages WHERE message_id='sms-native:21'",[],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).unwrap(),(" answer ".into(),"outgoing".into(),"fixture-original".into()));
    assert_eq!(db.query_row("SELECT COUNT(*) FROM workspace_events WHERE source='sms'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    let history=HistoryCursor::from_existing_json(prior.as_deref()).unwrap();
    let observed=observe_page(&history,&json!({"messages":[{"id":"sms-native:21","contact_number":"900","body":" answer ","direction":"outgoing","receipt_id":"conflicting","receivedAt":"1970-01-01T00:01:40Z"}],"next_after_id":23,"snapshot_id":23,"has_more":false,"pending_ids":[]}),None).unwrap();
    let selected=observed.ordinary_selection(prior.as_deref()).unwrap();
    let rows=[complete(&selected.rows[0])];
    let tx=db.transaction().unwrap();
    assert!(stage_complete_text_rows_with_sms(&tx,"owner",SelectedIngressAccount::Sms,&rows,&mut ||Ok(103.),Some(&selected.rows)).is_err());
    tx.rollback().unwrap();
    assert_eq!(db.query_row("SELECT value FROM user_preferences WHERE key='source_cursor:sms-native-history:sms'",[],|r|r.get::<_,String>(0)).unwrap(),prior.unwrap());
    assert_eq!(db.query_row("SELECT outbox_receipt FROM messages WHERE message_id='sms-native:21'",[],|r|r.get::<_,String>(0)).unwrap(),"fixture-original");
}

#[test]
fn actual_vk_personal_text_page_and_exact_peer_cursor(){
    let mut db=fixture();
    db.execute("INSERT INTO main.provider_accounts(user_id,id,provider,enabled,can_read,credential_ref) VALUES('owner','vk:42','vk',1,1,'connector:fixture')",[]).unwrap();
    let account=SelectedIngressAccount::Vk{account_ref:"vk:42",credential_ref:"connector:fixture",peer_id:"111"};
    let rows=[
        CompleteTextIngressRow{message:InboundMessageRow{message_id:"vk:42|111:11",peer_id:"111",sender:"111",body:"  fiction  ",direction:"incoming",received_at:1001.,sender_is_bot:false,edited_at:None,provider_read:Some(true),provider_reply_to:"",provider_thread_id:"",reconciliation:true,attachments_present:false},sender_name:"Fixture",conversation_title:"Fixture",conversation_kind:"direct",attachments:&[]},
        CompleteTextIngressRow{message:InboundMessageRow{message_id:"vk:42|111:12",peer_id:"111",sender:"42",body:"answer",direction:"outgoing",received_at:1002.,sender_is_bot:false,edited_at:None,provider_read:None,provider_reply_to:"",provider_thread_id:"",reconciliation:true,attachments_present:false},sender_name:"",conversation_title:"Fixture",conversation_kind:"direct",attachments:&[]},
    ];
    let tx=db.transaction().unwrap();
    assert!(prepare_cursor(&tx,"owner",account,SelectedPageCursor::Vk{prior:None,candidate:13},&rows).is_err());
    let cursor=prepare_cursor(&tx,"owner",account,SelectedPageCursor::Vk{prior:None,candidate:12},&rows).unwrap();
    let staged=stage_complete_text_rows(&tx,"owner",account,&rows,&mut ||Ok(1100.)).unwrap();
    let cursor=apply_cursor(&tx,"owner",cursor,1100.).unwrap();
    staged.recheck(&tx,"owner",account).unwrap();
    verify_cursor_readback(&tx,"owner",&cursor).unwrap();
    tx.commit().unwrap();
    staged.recheck(&db,"owner",account).unwrap();
    verify_cursor_readback(&db,"owner",&cursor).unwrap();
    assert_eq!(db.query_row("SELECT conversation_key FROM conversations WHERE account_ref='vk:42'",[],|r|r.get::<_,String>(0)).unwrap(),"vk:vk:42:111");
    assert_eq!(db.query_row("SELECT value FROM user_preferences WHERE key='vk-personal:message-cursor:vk:42:111'",[],|r|r.get::<_,String>(0)).unwrap(),"12");
}

#[test]
fn actual_vk_attachment_metadata_upsert_and_durable_readback(){
    let mut db=fixture();
    db.execute("INSERT INTO main.provider_accounts(user_id,id,provider,enabled,can_read,credential_ref) VALUES('owner','vk:42','vk',1,1,'connector:fixture')",[]).unwrap();
    let account=SelectedIngressAccount::Vk{account_ref:"vk:42",credential_ref:"connector:fixture",peer_id:"111"};
    let attachments=[
      MaxIngressAttachment{kind:"image",content_type:Some("image/jpeg"),filename:Some("photo-2.jpg"),size:None,src:Some("https://fixture.userapi.com/large.jpg"),attachment_id:Some("photo-7_2_synthetic_key")},
      MaxIngressAttachment{kind:"doc",content_type:Some("application/pdf"),filename:Some("fixture.pdf"),size:Some(123),src:Some("https://fixture.vk.com/file.pdf"),attachment_id:Some("doc111_3")}
    ];
    let rows=[CompleteTextIngressRow{message:InboundMessageRow{message_id:"vk:42|111:21",peer_id:"111",sender:"111",body:"[Вложение VK]",direction:"incoming",received_at:1001.,sender_is_bot:false,edited_at:None,provider_read:None,provider_reply_to:"",provider_thread_id:"",reconciliation:true,attachments_present:true},sender_name:"Fixture",conversation_title:"Fixture",conversation_kind:"direct",attachments:&attachments}];
    let tx=db.transaction().unwrap();
    let cursor=prepare_cursor(&tx,"owner",account,SelectedPageCursor::Vk{prior:None,candidate:21},&rows).unwrap();
    let staged=stage_complete_text_rows(&tx,"owner",account,&rows,&mut ||Ok(1100.)).unwrap();
    let cursor=apply_cursor(&tx,"owner",cursor,1100.).unwrap();
    staged.recheck(&tx,"owner",account).unwrap();
    tx.commit().unwrap();
    staged.recheck(&db,"owner",account).unwrap();
    verify_cursor_readback(&db,"owner",&cursor).unwrap();
    assert_eq!(db.query_row("SELECT provider_ref FROM message_attachments WHERE source='vk' AND idx=0",[],|r|r.get::<_,String>(0)).unwrap(),"photo-7_2_synthetic_key");
    assert_eq!(db.query_row("SELECT provider_ref FROM message_attachments WHERE source='vk' AND idx=1",[],|r|r.get::<_,String>(0)).unwrap(),"doc111_3");
}

#[test]
fn actual_yandex_catalog_same_tx_and_initial_backfill_control_timestamp(){
    let mut db=fixture();
    db.execute("INSERT INTO main.provider_accounts(user_id,id,provider,enabled,can_read,credential_ref) VALUES('owner','yandex:123','yandex',1,1,'connector:fixture')",[]).unwrap();
    let account=SelectedIngressAccount::Yandex{account_ref:"yandex:123",credential_ref:"connector:fixture",peer_id:"0/0/fixture-room",own_guid:"fixture-self"};
    let rows=[
      CompleteTextIngressRow{message:InboundMessageRow{message_id:"yandex:123|0/0/fixture-room:1700000000000010",peer_id:"0/0/fixture-room",sender:"fixture-self",body:"answer",direction:"outgoing",received_at:1700000000000010u64 as f64/1_000_000.,sender_is_bot:false,edited_at:None,provider_read:None,provider_reply_to:"",provider_thread_id:"",reconciliation:true,attachments_present:false},sender_name:"Fixture Self",conversation_title:"Fixture Group",conversation_kind:"group",attachments:&[]},
      CompleteTextIngressRow{message:InboundMessageRow{message_id:"yandex:123|0/0/fixture-room:1700000000000009",peer_id:"0/0/fixture-room",sender:"fixture-other",body:"hello",direction:"incoming",received_at:1700000000000009u64 as f64/1_000_000.,sender_is_bot:false,edited_at:None,provider_read:None,provider_reply_to:"",provider_thread_id:"",reconciliation:true,attachments_present:false},sender_name:"Fixture Other",conversation_title:"Fixture Group",conversation_kind:"group",attachments:&[]},
    ];
    let raw=[1700000000000010,1700000000000009,1700000000000008];
    let tx=db.transaction().unwrap();
    assert!(prepare_cursor(&tx,"owner",account,SelectedPageCursor::YandexCatalog{prior:None,timestamps:&raw[1..]},&rows).is_err());
    let cursor=prepare_cursor(&tx,"owner",account,SelectedPageCursor::YandexCatalog{prior:None,timestamps:&raw},&rows).unwrap();
    let page=stage_complete_text_rows(&tx,"owner",account,&rows,&mut ||Ok(1100.)).unwrap();
    let cursor=apply_cursor(&tx,"owner",cursor,1100.).unwrap();
    page.recheck(&tx,"owner",account).unwrap();
    verify_cursor_readback(&tx,"owner",&cursor).unwrap();
    tx.commit().unwrap();
    page.recheck(&db,"owner",account).unwrap();
    verify_cursor_readback(&db,"owner",&cursor).unwrap();
    assert_eq!(db.query_row("SELECT value FROM user_preferences WHERE key='yandex:backfill:yandex:123:0/0/fixture-room'",[],|r|r.get::<_,String>(0)).unwrap(),"1700000000000008");
    assert_eq!(db.query_row("SELECT conversation_key FROM conversations WHERE account_ref='yandex:123'",[],|r|r.get::<_,String>(0)).unwrap(),"yandex:yandex:123:0/0/fixture-room");
    assert_eq!(db.query_row("SELECT COUNT(*) FROM user_preferences WHERE key='yandex:sync-ready:yandex:123'",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    let tx=db.transaction().unwrap();
    let prior=Some("1700000000000008");
    let next=prepare_cursor(&tx,"owner",account,SelectedPageCursor::YandexCatalog{prior,timestamps:&raw},&rows).unwrap();
    let next=apply_cursor(&tx,"owner",next,1200.).unwrap();
    assert!(!next.changed);
    tx.rollback().unwrap();
}
