use super::*;
fn fixture() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(r#"CREATE TABLE users(id TEXT,username TEXT,role TEXT);CREATE TABLE settings(key TEXT,value TEXT);
INSERT INTO users VALUES('fixture-owner','fixture-display','owner');INSERT INTO settings VALUES('service_owner_user_id','fixture-owner');
CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,can_read INTEGER,enabled INTEGER,credential_ref TEXT,PRIMARY KEY(user_id,id));
CREATE TABLE user_preferences(user_id TEXT,key TEXT,value TEXT,updated_at REAL,PRIMARY KEY(user_id,key));
CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,conversation_key TEXT,sender TEXT,route_id TEXT,identity_id TEXT,response_mode TEXT,updated_at REAL,PRIMARY KEY(user_id,id));
CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at REAL,sender_is_bot INTEGER,edited_at REAL,provider_read INTEGER,outbox_receipt TEXT,provider_reply_to TEXT,provider_thread_id TEXT,deleted_at REAL,seen_at REAL,PRIMARY KEY(user_id,source,message_id));
CREATE TABLE conversation_summaries(user_id TEXT,conversation_id TEXT,through_message_rowid INTEGER);
CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,eligible INTEGER,reconciled INTEGER,queued_at REAL,UNIQUE(user_id,source,message_id));
CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,PRIMARY KEY(user_id,conversation_kind));
CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,reason TEXT,created_at REAL,updated_at REAL,PRIMARY KEY(user_id,conversation_id));
CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,source TEXT,reason TEXT,created_at REAL,updated_at REAL,PRIMARY KEY(user_id,conversation_id));
CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,PRIMARY KEY(user_id,old_id));
CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,PRIMARY KEY(user_id,source,message_id,idx));
CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,updated_at REAL,is_explicit INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(user_id,source,sender));
CREATE TABLE identities(user_id TEXT,source TEXT,external_id TEXT,identity_id TEXT,PRIMARY KEY(user_id,source,external_id));
CREATE TABLE reply_rules(user_id TEXT,identity_id TEXT,source TEXT,route_id TEXT,response_mode TEXT,PRIMARY KEY(user_id,identity_id,source));
CREATE TABLE contact_address_aliases(user_id TEXT,address TEXT,conversation_id TEXT,PRIMARY KEY(user_id,address));CREATE TABLE search_profiles(user_id TEXT,conversation_id TEXT,username TEXT,first_name TEXT,last_name TEXT,phone TEXT,PRIMARY KEY(user_id,conversation_id));CREATE TABLE telegram_read_state(user_id TEXT,account_ref TEXT,peer_id TEXT,inbox_max INTEGER,outbox_max INTEGER NOT NULL DEFAULT 0,unread_count INTEGER,unread_observed_at REAL,PRIMARY KEY(user_id,account_ref,peer_id)); "#).unwrap();
    db.execute(
        "INSERT INTO telegram_read_state(user_id,account_ref,peer_id,inbox_max) VALUES('fixture-owner','telegram:fixture','88',17)",
        [],
    )
    .unwrap();
    db
}
fn incoming(cursor: &str) -> PassiveTelegramIncoming {
    project_passive_incoming(&json!({"route_id":"telegram","account_id":"telegram:fixture","event":{"event_type":"new_message","cursor":cursor,"message":{"id":17,"peer_id":88,"message":"  original  ","date":"2024-01-02T03:04:05+00:00","outgoing":false,"sender_id":88,"reply_to_msg_id":5}}}),1730000000.0).unwrap()
}
#[test]
fn actual_passive_message_transaction_replay_and_newer_legacy_version_readback() {
    let mut db = fixture();
    let input = incoming("00123");
    let mut tx = db.transaction().unwrap();
    assert!(stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        &input,
        1730000000.0,
        |_| Err(Error::Scope)
    )
    .is_err());
    let count: i64 = tx
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
    tx.rollback().unwrap();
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
    let row: (String, Option<bool>, String) = db
        .query_row(
            "SELECT body,provider_read,provider_reply_to FROM messages",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(row, ("  original  ".into(), Some(true), "5".into()));
    let mut tx = db.transaction().unwrap();
    let replay = stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        &input,
        1730000001.0,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(replay.response()["accepted"], false);
    tx.commit().unwrap();
    replay.verify(&db).unwrap();
    db.execute(
        "UPDATE messages SET message_id='88:17',body='newer edit',edited_at=?1",
        params![input.received_at + 10.0],
    )
    .unwrap();
    let input2 = incoming("00124");
    let mut tx = db.transaction().unwrap();
    let newer = stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        &input2,
        1730000002.0,
        |_| Ok(()),
    )
    .unwrap();
    tx.commit().unwrap();
    newer.verify(&db).unwrap();
    assert_eq!(newer.response()["cursor"], "00124");
    assert_eq!(newer.response()["accepted"], false);
    assert_eq!(newer.stored_id, "88:17");
    assert_eq!(newer.message.body, "newer edit");
    let n: i64 = db
        .query_row("SELECT COUNT(*) FROM workspace_events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn actual_passive_control_outbox_watermark_and_gap_same_transaction() {
    let mut db = fixture();
    db.execute_batch("INSERT INTO conversations VALUES('fixture-owner','c','telegram','telegram:fixture','88','direct','telegram:telegram:fixture:88','88','telegram',NULL,'approve',0);
        INSERT INTO conversations VALUES('fixture-owner','other','telegram','telegram:other','88','direct','telegram:telegram:other:88','88','telegram',NULL,'approve',0);
        INSERT INTO messages VALUES('fixture-owner','telegram','88:10','c','88','out','outgoing',100.0,0,NULL,NULL,'','','',NULL,NULL);
        INSERT INTO messages VALUES('fixture-owner','telegram','telegram:fixture|88:20','c','88','later','outgoing',101.0,0,NULL,NULL,'','','',NULL,NULL);
        INSERT INTO messages VALUES('fixture-owner','telegram','telegram:fixture|88:5','c','88','in','incoming',102.0,0,NULL,NULL,'','','',NULL,NULL);
        INSERT INTO messages VALUES('fixture-owner','telegram','telegram:other|88:2','other','88','foreign','outgoing',103.0,0,NULL,NULL,'','','',NULL,NULL);").unwrap();
    let read = |max, cursor| {
        project_passive_control(&json!({"route_id":"telegram","account_id":"telegram:fixture","event":{"event_type":"message_read","cursor":cursor,"inbox":false,"peer_id":88,"max_id":max}})).unwrap().unwrap()
    };
    let mut tx = db.transaction().unwrap();
    assert!(control::stage_control(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        read(10, "0001"),
        1730000000.0,
        |_| Err(Error::Scope)
    )
    .is_err());
    let marked: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE provider_read=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(marked, 0);
    tx.rollback().unwrap();
    let mut tx = db.transaction().unwrap();
    let first = control::stage_control(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        read(10, "0001"),
        1730000000.0,
        |_| Ok(()),
    )
    .unwrap();
    tx.commit().unwrap();
    first.verify(&db).unwrap();
    assert_eq!(
        first.response(),
        json!({"account_id":"telegram:fixture","cursor":"0001"})
    );
    let mut tx = db.transaction().unwrap();
    let second = control::stage_control(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        read(7, "0002"),
        1730000001.0,
        |_| Ok(()),
    )
    .unwrap();
    tx.commit().unwrap();
    second.verify(&db).unwrap();
    let state:(i64,i64)=db.query_row("SELECT inbox_max,outbox_max FROM telegram_read_state WHERE user_id='fixture-owner' AND account_ref='telegram:fixture' AND peer_id='88'",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(state, (17, 10));
    let marked: String = db
        .query_row(
            "SELECT message_id FROM messages WHERE provider_read=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(marked, "88:10");
    let gap = || {
        project_passive_control(&json!({"route_id":"telegram","account_id":"telegram:fixture","event":{"event_type":"gap_detected","cursor":"0003"}})).unwrap().unwrap()
    };
    for at in [1730000002.0, 1730000003.0] {
        let mut tx = db.transaction().unwrap();
        let receipt = control::stage_control(
            &mut tx,
            "fixture-owner",
            "telegram:fixture",
            gap(),
            at,
            |_| Ok(()),
        )
        .unwrap();
        tx.commit().unwrap();
        receipt.verify(&db).unwrap();
        assert_eq!(
            receipt.response(),
            json!({"account_id":"telegram:fixture","cursor":"0003","peers":{"88":20}})
        );
    }
    let event: (String, f64) = db
        .query_row(
            "SELECT origin,received_at FROM telegram_passive_events",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(event, ("incomplete".into(), 1730000002.0));
}

#[test]
fn actual_passive_outgoing_origin_upgrade_and_rollback() {
    fn outgoing_frame(origin: &str, cursor: &str, body: &str, date: &str) -> Value {
        json!({"route_id":"telegram","account_id":"telegram:fixture","event":{"event_type":"new_message","cursor":cursor,"origin":origin,"message":{"id":21,"peer_id":88,"message":body,"date":date,"outgoing":true,"sender_id":123,"reply_to_msg_id":5}}})
    }
    fn outgoing_message(origin: &str, cursor: &str, body: &str, date: &str) -> PassiveTelegramIncoming {
        project_passive_incoming(&outgoing_frame(origin, cursor, body, date),1730000000.0).unwrap()
    }
    fn outgoing(origin: &str, cursor: &str) -> PassiveTelegramIncoming {
        outgoing_message(origin, cursor, "synthetic outgoing", "2024-01-02T03:04:05+00:00")
    }
    let mut db = fixture();
    db.execute(
        "UPDATE telegram_read_state SET outbox_max=0,inbox_max=0",
        [],
    )
    .unwrap();
    let input = outgoing("connector", "000");
    let mut rejected = db.transaction().unwrap();
    assert!(stage_passive(
        &mut rejected,
        "fixture-owner",
        "telegram:fixture",
        &input,
        1730000000.0,
        |_| Err(Error::Scope)
    )
    .is_err());
    assert_eq!(
        rejected
            .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    rejected.rollback().unwrap();
    for (origin, cursor, at, accepted) in [
        ("unattributed", "001", 1730000000.0, true),
        ("connector", "002", 1730000001.0, false),
        ("unattributed", "003", 1730000002.0, false),
    ] {
        if origin == "connector" {
            // The retained account/peer watermark, not the incoming origin
            // claim, is the one independently observed read-state advance.
            db.execute("UPDATE telegram_read_state SET outbox_max=21", []).unwrap();
        }
        let input = outgoing(origin, cursor);
        let mut tx = db.transaction().unwrap();
        let staged = stage_passive(
            &mut tx,
            "fixture-owner",
            "telegram:fixture",
            &input,
            at,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(staged.response()["accepted"], accepted);
        tx.commit().unwrap();
        staged.verify(&db).unwrap();
        let observed: Option<bool> = db.query_row("SELECT provider_read FROM messages", [], |r|r.get(0)).unwrap();
        assert_eq!(observed, if accepted { None } else { Some(true) });
    }
    let row:(String,String,String,f64)=db.query_row("SELECT m.direction,m.sender,e.origin,e.received_at FROM messages m JOIN telegram_passive_events e ON e.event_key=m.message_id",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(
        row,
        (
            "outgoing".into(),
            "88".into(),
            "connector".into(),
            1730000000.0
        )
    );
    assert_eq!(
        db.query_row("SELECT provider_read FROM messages", [], |r| r
            .get::<_, bool>(0))
            .unwrap(),
        true
    );
    let stored = |db: &Connection| -> (String, f64, Option<f64>, String, Option<String>, Option<String>, i64, Option<i64>) {
        db.query_row("SELECT body,received_at,edited_at,outbox_receipt,provider_reply_to,provider_thread_id,sender_is_bot,provider_read FROM messages", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?))
        }).unwrap()
    };
    let before = stored(&db);
    assert_eq!(before.0, "synthetic outgoing");
    assert_eq!(before.2, None);
    assert!(before.3.is_empty());
    let mut changed_sender = outgoing("connector", "006");
    changed_sender.sender = "999".into();
    let mut changed_clock = outgoing("connector", "007");
    changed_clock.edited_at = Some(changed_clock.received_at + 1.0);
    let mut unknown_clock = outgoing("connector", "008");
    unknown_clock.original_at = None;
    let mut changed_reply = outgoing("connector", "014");
    changed_reply.reply_to = "6".into();
    let mut changed_thread = outgoing("connector", "015");
    changed_thread.thread_id = "unexpected-thread".into();
    let mut claimed_read = outgoing("connector", "016");
    claimed_read.provider_read = Some(false);
    let mut changed_attachment = outgoing("connector", "009");
    changed_attachment.attachments.push(userio_core::telegram_passive_projection::PassiveTelegramAttachment {
        idx: 0, kind: "photo".into(), content_type: "image/png".into(),
        filename: "fixture.png".into(), size: None, provider_media_id: None,
    });
    for changed in [
        outgoing_message("connector", "004", "unproved replacement", "2024-01-02T03:04:05+00:00"),
        outgoing_message("connector", "005", "synthetic outgoing", "2024-01-02T03:04:06+00:00"),
        changed_sender, changed_clock, unknown_clock, changed_attachment,
        changed_reply, changed_thread, claimed_read,
    ] {
        let mut tx = db.transaction().unwrap();
        assert!(matches!(stage_passive(
            &mut tx, "fixture-owner", "telegram:fixture", &changed, 1730000003.0, |_| Ok(())
        ), Err(Error::Conflict)));
        assert_eq!(stored(&tx), before);
        tx.rollback().unwrap();
    }
    assert_eq!(stored(&db), before);
    // Previous media makes the replay ineligible even if this delivery omits it.
    db.execute("INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename) VALUES('fixture-owner','telegram','telegram:fixture|88:21',0,'photo','image/png','prior.png')", []).unwrap();
    let with_prior_media = outgoing("connector", "017");
    let mut tx = db.transaction().unwrap();
    assert!(matches!(stage_passive(
        &mut tx, "fixture-owner", "telegram:fixture", &with_prior_media, 1730000003.0, |_| Ok(())
    ), Err(Error::Conflict)));
    assert_eq!(stored(&tx), before);
    assert_eq!(tx.query_row("SELECT filename FROM message_attachments", [], |r|r.get::<_, String>(0)).unwrap(), "prior.png");
    tx.rollback().unwrap();
    db.execute("DELETE FROM message_attachments", []).unwrap();

    // A replay cannot fill formerly empty canonical reply/thread metadata.
    let mut tx = db.transaction().unwrap();
    tx.execute("UPDATE messages SET provider_reply_to='',provider_thread_id=''", []).unwrap();
    let empty_metadata = stored(&tx);
    let nonempty_reply = outgoing("connector", "018");
    assert!(matches!(stage_passive(
        &mut tx, "fixture-owner", "telegram:fixture", &nonempty_reply, 1730000003.0, |_| Ok(())
    ), Err(Error::Conflict)));
    let mut nonempty_thread = outgoing("connector", "019");
    nonempty_thread.reply_to.clear();
    nonempty_thread.thread_id = "unexpected-thread".into();
    assert!(matches!(stage_passive(
        &mut tx, "fixture-owner", "telegram:fixture", &nonempty_thread, 1730000003.0, |_| Ok(())
    ), Err(Error::Conflict)));
    assert_eq!(stored(&tx), empty_metadata);
    tx.rollback().unwrap();

    assert!(project_passive_incoming(
        &outgoing_frame("unknown", "010", "synthetic outgoing", "2024-01-02T03:04:05+00:00"), 1730000000.0
    ).is_err());
    let mut no_origin = outgoing("connector", "011");
    no_origin.outgoing_origin = None;
    let mut tx = db.transaction().unwrap();
    assert!(matches!(stage_passive(
        &mut tx, "fixture-owner", "telegram:fixture", &no_origin, 1730000003.0, |_| Ok(())
    ), Err(Error::Scope)));
    tx.rollback().unwrap();
    let repeat = outgoing("connector", "012");
    let mut tx = db.transaction().unwrap();
    let replay = stage_passive(
        &mut tx, "fixture-owner", "telegram:fixture", &repeat, 1730000004.0, |_| Ok(())
    ).unwrap();
    assert_eq!(replay.response()["accepted"], false);
    assert_eq!(stored(&tx), before);
    tx.commit().unwrap();
    replay.verify(&db).unwrap();
    assert_eq!(db.query_row("SELECT origin,received_at FROM telegram_passive_events", [], |r|
        Ok((r.get::<_, String>(0)?,r.get::<_, f64>(1)?))).unwrap(),
        ("connector".into(),1730000000.0));
    let input = outgoing("connector", "013");
    let mut tx = db.transaction().unwrap();
    assert!(stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:foreign",
        &input,
        1730000003.0,
        |_| Ok(())
    )
    .is_err());
    tx.rollback().unwrap();
    assert_eq!(
        db.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        1
    );
}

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
        assert!(stage_passive(&mut tx, "fixture-owner", account, &input, 1730000000.0,
            |_| if fail_guard { Err(Error::Scope) } else { Ok(()) }).is_err());
        assert_eq!(tx.query_row("SELECT COUNT(*) FROM messages", [], |r|r.get::<_,i64>(0)).unwrap(), 0);
        assert!(!tx.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='voice_transcription_retries')", [], |r|r.get::<_,bool>(0)).unwrap());
        tx.rollback().unwrap();
    }
    let mut tx = db.transaction().unwrap();
    let staged = stage_passive(&mut tx,"fixture-owner","telegram:fixture",&input,1730000000.0, |_| Ok(())).unwrap();
    tx.commit().unwrap();
    staged.verify(&db).unwrap();
    assert_eq!(staged.response()["accepted"], true);
    assert!(!staged.response().to_string().contains("synthetic-private-handle"));
    let (body,kind,mime,status,raw_ref):(String,String,String,String,Option<String>) = db.query_row(
        "SELECT m.body,a.kind,a.content_type,a.transcription_status,a.provider_ref FROM messages m JOIN message_attachments a ON a.user_id=m.user_id AND a.source=m.source AND a.message_id=m.message_id", [],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap();
    assert_eq!((body.as_str(),kind.as_str(),mime.as_str(),status.as_str(),raw_ref), ("[Voice message]","voice","audio/ogg","retryable",None));
    let (key,entry,payload,attempts):(String,String,String,i64)=db.query_row("SELECT retry_key,entry_json,payload_json,attempts FROM voice_transcription_retries",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(key,"fixture-owner|telegram:fixture|88:32");
    assert_eq!(serde_json::from_str::<Value>(&entry).unwrap(), json!({"user_id":"fixture-owner","account_ref":"telegram:fixture"}));
    assert_eq!(serde_json::from_str::<Value>(&payload).unwrap()["event"]["message"]["media"]["media_handle"],"synthetic-private-handle");
    assert_eq!(attempts,0);
    db.execute("UPDATE voice_transcription_retries SET attempts=3,next_attempt=1730000100.0",[]).unwrap();
    let duplicate = project_passive_incoming(&voice_frame(json!("synthetic-private-handle"),"00124"),1730000001.0).unwrap();
    let mut tx=db.transaction().unwrap();
    let staged=stage_passive(&mut tx,"fixture-owner","telegram:fixture",&duplicate,1730000001.0, |_|Ok(())).unwrap();
    tx.commit().unwrap(); staged.verify(&db).unwrap();
    assert_eq!(staged.response()["accepted"],false);
    assert_eq!(db.query_row("SELECT attempts FROM voice_transcription_retries",[],|r|r.get::<_,i64>(0)).unwrap(),3);
    let mismatch=project_passive_incoming(&voice_frame(json!("different-handle"),"00125"),1730000002.0).unwrap();
    let mut tx=db.transaction().unwrap();
    assert!(stage_passive(&mut tx,"fixture-owner","telegram:fixture",&mismatch,1730000002.0, |_|Ok(())).is_err());
    tx.rollback().unwrap();
    assert_eq!(db.query_row("SELECT COUNT(*) FROM voice_transcription_retries",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    // A previous consumer may have completed the exact stored voice. Replay must not erase it or enqueue it again.
    db.execute_batch("DELETE FROM voice_transcription_retries; UPDATE messages SET body='[Voice message]' || char(10) || 'synthetic transcript'; UPDATE message_attachments SET transcript='synthetic transcript',transcription_status='completed'").unwrap();
    let mut tx=db.transaction().unwrap();
    let staged=stage_passive(&mut tx,"fixture-owner","telegram:fixture",&duplicate,1730000003.0, |_|Ok(())).unwrap();
    tx.commit().unwrap(); staged.verify(&db).unwrap();
    assert_eq!(staged.response()["accepted"],false);
    assert_eq!(db.query_row("SELECT body FROM messages",[],|r|r.get::<_,String>(0)).unwrap(),"[Voice message]\nsynthetic transcript");
    assert_eq!(db.query_row("SELECT COUNT(*) FROM voice_transcription_retries",[],|r|r.get::<_,i64>(0)).unwrap(),0);
}

#[test]
fn completed_voice_duplicate_requires_exact_legacy_transcript_truncation() {
    let mut db = fixture();
    let input = project_passive_incoming(
        &voice_frame(json!("synthetic-private-handle"), "00123"),
        1730000000.0,
    ).unwrap();
    let mut tx = db.transaction().unwrap();
    stage_passive(&mut tx, "fixture-owner", "telegram:fixture", &input, 1730000000.0,
        |_| Ok(())).unwrap();
    tx.commit().unwrap();
    // The existing Python consumer stores the first 32000 Unicode characters
    // of the transcript in the attachment and the complete text in the body.
    db.execute_batch("DELETE FROM voice_transcription_retries; UPDATE message_attachments SET transcription_status='completed'").unwrap();
    let shown = "é界🙂".repeat(10667);
    let body = format!("[Voice message]\n{shown}");
    let expected = shown.chars().take(32000).collect::<String>();
    for (transcript, accept) in [("é界".to_owned(), false), (expected, true)] {
        db.execute("UPDATE messages SET body=?1", [&body]).unwrap();
        db.execute("UPDATE message_attachments SET transcript=?1", [&transcript]).unwrap();
        let mut tx = db.transaction().unwrap();
        let staged = stage_passive(&mut tx, "fixture-owner", "telegram:fixture", &input,
            1730000001.0, |_| Ok(()));
        if accept {
            let staged = staged.unwrap();
            tx.commit().unwrap();
            staged.verify(&db).unwrap();
            assert_eq!(staged.response()["accepted"], false);
        } else {
            assert!(matches!(staged, Err(Error::Conflict)));
            tx.rollback().unwrap();
        }
        assert_eq!(db.query_row("SELECT body FROM messages", [], |r|r.get::<_,String>(0)).unwrap(), body);
        assert_eq!(db.query_row("SELECT transcript FROM message_attachments", [], |r|r.get::<_,String>(0)).unwrap(), transcript);
        assert_eq!(db.query_row("SELECT COUNT(*) FROM voice_transcription_retries", [], |r|r.get::<_,i64>(0)).unwrap(), 0);
    }
}

#[test]
fn malformed_voice_handle_is_not_silently_admitted_as_plain_text() {
    for handle in [Value::Null,json!(""),json!(42),json!("x".repeat(513))] {
        assert!(project_passive_incoming(&voice_frame(handle,"00123"),1730000000.0).is_err());
    }
}
