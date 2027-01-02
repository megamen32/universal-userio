use super::*;

#[test]
fn actual_passive_outgoing_origin_upgrade_and_rollback() {
    fn outgoing_frame(origin: &str, cursor: &str, body: &str, date: &str) -> Value {
        json!({"route_id":"telegram","account_id":"telegram:fixture","event":{"event_type":"new_message","cursor":cursor,"origin":origin,"message":{"id":21,"peer_id":88,"message":body,"date":date,"outgoing":true,"sender_id":123,"reply_to_msg_id":5}}})
    }
    fn outgoing_message(
        origin: &str,
        cursor: &str,
        body: &str,
        date: &str,
    ) -> PassiveTelegramIncoming {
        project_passive_incoming(&outgoing_frame(origin, cursor, body, date), 1730000000.0).unwrap()
    }
    fn outgoing(origin: &str, cursor: &str) -> PassiveTelegramIncoming {
        outgoing_message(
            origin,
            cursor,
            "synthetic outgoing",
            "2024-01-02T03:04:05+00:00",
        )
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
            db.execute("UPDATE telegram_read_state SET outbox_max=21", [])
                .unwrap();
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
        let observed: Option<bool> = db
            .query_row("SELECT provider_read FROM messages", [], |r| r.get(0))
            .unwrap();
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
    let stored = |db: &Connection| -> (
        String,
        f64,
        Option<f64>,
        String,
        Option<String>,
        Option<String>,
        i64,
        Option<i64>,
    ) {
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
    changed_attachment.attachments.push(
        userio_core::telegram_passive_projection::PassiveTelegramAttachment {
            idx: 0,
            kind: "photo".into(),
            content_type: "image/png".into(),
            filename: "fixture.png".into(),
            size: None,
            provider_media_id: None,
        },
    );
    for changed in [
        outgoing_message(
            "connector",
            "004",
            "unproved replacement",
            "2024-01-02T03:04:05+00:00",
        ),
        outgoing_message(
            "connector",
            "005",
            "synthetic outgoing",
            "2024-01-02T03:04:06+00:00",
        ),
        changed_sender,
        changed_clock,
        unknown_clock,
        changed_attachment,
        changed_reply,
        changed_thread,
        claimed_read,
    ] {
        let mut tx = db.transaction().unwrap();
        assert!(matches!(
            stage_passive(
                &mut tx,
                "fixture-owner",
                "telegram:fixture",
                &changed,
                1730000003.0,
                |_| Ok(())
            ),
            Err(Error::Conflict)
        ));
        assert_eq!(stored(&tx), before);
        tx.rollback().unwrap();
    }
    assert_eq!(stored(&db), before);
    // Previous media makes the replay ineligible even if this delivery omits it.
    db.execute("INSERT INTO message_attachments(user_id,source,message_id,idx,kind,content_type,filename) VALUES('fixture-owner','telegram','telegram:fixture|88:21',0,'photo','image/png','prior.png')", []).unwrap();
    let with_prior_media = outgoing("connector", "017");
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        stage_passive(
            &mut tx,
            "fixture-owner",
            "telegram:fixture",
            &with_prior_media,
            1730000003.0,
            |_| Ok(())
        ),
        Err(Error::Conflict)
    ));
    assert_eq!(stored(&tx), before);
    assert_eq!(
        tx.query_row("SELECT filename FROM message_attachments", [], |r| r
            .get::<_, String>(0))
            .unwrap(),
        "prior.png"
    );
    tx.rollback().unwrap();
    db.execute("DELETE FROM message_attachments", []).unwrap();

    // A replay cannot fill formerly empty canonical reply/thread metadata.
    let mut tx = db.transaction().unwrap();
    tx.execute(
        "UPDATE messages SET provider_reply_to='',provider_thread_id=''",
        [],
    )
    .unwrap();
    let empty_metadata = stored(&tx);
    let nonempty_reply = outgoing("connector", "018");
    assert!(matches!(
        stage_passive(
            &mut tx,
            "fixture-owner",
            "telegram:fixture",
            &nonempty_reply,
            1730000003.0,
            |_| Ok(())
        ),
        Err(Error::Conflict)
    ));
    let mut nonempty_thread = outgoing("connector", "019");
    nonempty_thread.reply_to.clear();
    nonempty_thread.thread_id = "unexpected-thread".into();
    assert!(matches!(
        stage_passive(
            &mut tx,
            "fixture-owner",
            "telegram:fixture",
            &nonempty_thread,
            1730000003.0,
            |_| Ok(())
        ),
        Err(Error::Conflict)
    ));
    assert_eq!(stored(&tx), empty_metadata);
    tx.rollback().unwrap();

    assert!(project_passive_incoming(
        &outgoing_frame(
            "unknown",
            "010",
            "synthetic outgoing",
            "2024-01-02T03:04:05+00:00"
        ),
        1730000000.0
    )
    .is_err());
    let mut no_origin = outgoing("connector", "011");
    no_origin.outgoing_origin = None;
    let mut tx = db.transaction().unwrap();
    assert!(matches!(
        stage_passive(
            &mut tx,
            "fixture-owner",
            "telegram:fixture",
            &no_origin,
            1730000003.0,
            |_| Ok(())
        ),
        Err(Error::Scope)
    ));
    tx.rollback().unwrap();
    let repeat = outgoing("connector", "012");
    let mut tx = db.transaction().unwrap();
    let replay = stage_passive(
        &mut tx,
        "fixture-owner",
        "telegram:fixture",
        &repeat,
        1730000004.0,
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(replay.response()["accepted"], false);
    assert_eq!(stored(&tx), before);
    tx.commit().unwrap();
    replay.verify(&db).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT origin,received_at FROM telegram_passive_events",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?))
        )
        .unwrap(),
        ("connector".into(), 1730000000.0)
    );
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
