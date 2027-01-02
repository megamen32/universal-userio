use super::*;
use crate::{
    configured_auth_match::configured_service_match,
    configured_owner_principal::{
        configured_connected_poll_source::ConnectedPollCursor,
        configured_inbound_write::InboundWriteError,
        configured_max_poll_source::retain_selected_max,
    },
    ReadStore,
};
use rusqlite::{params, Connection, OpenFlags};
use serde_json::Value;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
use userio_max_adapter::{
    max_session::ObservedPersonalPeer,
    max_wire::WireValue as V,
    personal_ingress::{project_personal_ingress, ProjectedPersonalPage},
};
struct Fixture {
    path: PathBuf,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
fn fixture() -> (Fixture, Connection, ReadStore) {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let path = std::env::temp_dir().join(format!(
        "fictional-max-ingress-{}-{}.sqlite",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .unwrap();
    let fixture = Fixture { path };
    let writer = Connection::open(&fixture.path).unwrap();
    writer.execute_batch("CREATE TABLE users(id TEXT,username TEXT,role TEXT);CREATE TABLE settings(key TEXT,value TEXT);
       INSERT INTO users VALUES('fixture-owner','fixture-display','owner');INSERT INTO settings VALUES('service_owner_user_id','fixture-owner');
       CREATE TABLE provider_accounts(user_id TEXT,id TEXT,provider TEXT,display_name TEXT,can_read INTEGER,enabled INTEGER,credential_ref TEXT,PRIMARY KEY(user_id,id));
       INSERT INTO provider_accounts VALUES('fixture-owner','max:77','max','fictional',1,1,'connector:aaaaaaaabbbbbbbbcccccccc');
       CREATE TABLE user_preferences(user_id TEXT NOT NULL,key TEXT NOT NULL,value TEXT NOT NULL,updated_at REAL NOT NULL,PRIMARY KEY(user_id,key));
       INSERT INTO user_preferences VALUES('fixture-owner','max-personal:max:77:0','2000',0);
       CREATE TABLE conversations(user_id TEXT,id TEXT,source TEXT,account_ref TEXT,peer_id TEXT,conversation_kind TEXT,conversation_key TEXT,sender TEXT,route_id TEXT,identity_id TEXT,response_mode TEXT,updated_at REAL,PRIMARY KEY(user_id,id));
       INSERT INTO conversations VALUES('fixture-owner','fictional-conv','max','max:77','0','direct','max:max:77:0','88','max','','approve',0);
       CREATE TABLE messages(user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,sender TEXT,body TEXT,direction TEXT,received_at REAL,sender_is_bot INTEGER,edited_at REAL,provider_read INTEGER,outbox_receipt TEXT,provider_reply_to TEXT,provider_thread_id TEXT,deleted_at REAL,seen_at REAL,PRIMARY KEY(user_id,source,message_id));
       INSERT INTO messages VALUES('fixture-owner','max','max:77|0:2','fictional-conv','88','incoming equal','incoming',2.0,0,NULL,NULL,'','','',NULL,NULL);
       CREATE TABLE conversation_summaries(user_id TEXT,conversation_id TEXT,through_message_rowid INTEGER);
       CREATE TABLE workspace_events(seq INTEGER PRIMARY KEY AUTOINCREMENT,user_id TEXT,source TEXT,message_id TEXT,conversation_id TEXT,eligible INTEGER,reconciled INTEGER,queued_at REAL,UNIQUE(user_id,source,message_id));
       CREATE TABLE workspace_policy_defaults(user_id TEXT,conversation_kind TEXT,enabled INTEGER,PRIMARY KEY(user_id,conversation_kind));
       CREATE TABLE workspace_chat_rules(user_id TEXT,conversation_id TEXT,action TEXT,PRIMARY KEY(user_id,conversation_id));
       CREATE TABLE workspace_exclusions(user_id TEXT,conversation_id TEXT,PRIMARY KEY(user_id,conversation_id));
       CREATE TABLE phone_conversation_aliases(user_id TEXT,old_id TEXT,PRIMARY KEY(user_id,old_id));
       CREATE TABLE message_attachments(user_id TEXT,source TEXT,message_id TEXT,idx INTEGER,kind TEXT,content_type TEXT,filename TEXT,size INTEGER,src TEXT,attachment_id TEXT,provider_ref TEXT,transcript TEXT,transcription_status TEXT,transcription_model TEXT,provider_media_id TEXT,PRIMARY KEY(user_id,source,message_id,idx));
       CREATE TABLE contact_names(user_id TEXT,source TEXT,sender TEXT,name TEXT,updated_at REAL,is_explicit INTEGER NOT NULL DEFAULT 0,PRIMARY KEY(user_id,source,sender));
       CREATE TABLE identities(user_id TEXT,source TEXT,external_id TEXT,identity_id TEXT,PRIMARY KEY(user_id,source,external_id));
       CREATE TABLE reply_rules(user_id TEXT,identity_id TEXT,source TEXT,route_id TEXT,response_mode TEXT,PRIMARY KEY(user_id,identity_id,source));
       CREATE TABLE contact_address_aliases(user_id TEXT,address TEXT,conversation_id TEXT,PRIMARY KEY(user_id,address));").unwrap();
    let reader =
        Connection::open_with_flags(&fixture.path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    (fixture, writer, ReadStore { connection: reader })
}
fn owner(store: &ReadStore) -> crate::configured_owner_principal::VerifiedConfiguredOwner<'_> {
    store
        .observe_configured_owner(
            configured_service_match("Bearer fictional-max-ingress", "fictional-max-ingress")
                .unwrap()
                .unwrap(),
        )
        .unwrap()
}
fn wire(v: &Value) -> V {
    match v {
        Value::Null => V::Nil,
        Value::Bool(b) => V::Bool(*b),
        Value::Number(n) => {
            if let Some(v) = n.as_i64() {
                V::Integer(v.into())
            } else if let Some(v) = n.as_u64() {
                V::Integer(v.into())
            } else {
                V::Float(n.as_f64().unwrap())
            }
        }
        Value::String(s) => V::Text(s.clone()),
        Value::Array(a) => V::Array(a.iter().map(wire).collect()),
        Value::Object(o) => V::Map(
            o.iter()
                .map(|(k, v)| (V::Text(k.clone()), wire(v)))
                .collect(),
        ),
    }
}
fn page(name: &str) -> ProjectedPersonalPage {
    raw_page(name, true)
}
fn raw_page(name: &str, reached: bool) -> ProjectedPersonalPage {
    raw_page_with_prior(name, reached, None)
}
fn raw_page_with_prior(
    name: &str,
    reached: bool,
    prior_override: Option<&str>,
) -> ProjectedPersonalPage {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../userio-max-adapter/tests/fixtures/max_personal_ingress_legacy.json"
    ))
    .unwrap();
    let c = &fixture[name];
    let obs = ObservedPersonalPeer {
        peer_id: c["peer"].as_i64().unwrap(),
        raw_chat: wire(&c["chat"]),
        raw_rows: c["raw_rows"].as_array().unwrap().iter().map(wire).collect(),
        prior_cursor: prior_override
            .map(str::to_owned)
            .or_else(|| c["prior"].as_str().map(str::to_owned)),
        candidate_cursor: if reached {
            c["candidate"].as_i64()
        } else {
            None
        },
        reached,
    };
    project_personal_ingress(&obs, "max:77", "77").unwrap()
}
fn count(db: &Connection) -> i64 {
    db.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap()
}
fn cursor(db: &Connection) -> String {
    db.query_row("SELECT value FROM user_preferences WHERE user_id='fixture-owner' AND key='max-personal:max:77:0'",[],|r|r.get(0)).unwrap()
}
#[test]
fn actual_selected_max_row_stage_peer_zero_u64_native_id_and_cid_not_delivery() {
    let (_fixture, mut writer, store) = fixture();
    let owner = owner(&store);
    let source = owner
        .observe_configured_connected_poll_source(&store)
        .unwrap();
    let mut c = ConnectedPollCursor::default();
    let batch = source.next_batch(&mut c).unwrap();
    let retained =
        retain_selected_max(&store, &owner, batch.max_slot(0).unwrap().unwrap()).unwrap();
    let p = page("current");
    let mut tx = writer.transaction().unwrap();
    let receipt = retained
        .stage_personal_rows(&mut tx, &p, &mut |_| Ok(()))
        .unwrap();
    assert_eq!(receipt.counts(), (2, 1, 0));
    assert_eq!(count(&tx), 3);
    assert_eq!(cursor(&tx), "2000");
    let row:(String,String,String,String)=tx.query_row("SELECT conversation_id,body,direction,outbox_receipt FROM messages WHERE user_id='fixture-owner' AND message_id='max:77|0:9223372036854775808'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(
        row,
        (
            "fictional-conv".into(),
            "  own body  ".into(),
            "outgoing".into(),
            "".into()
        )
    );
    tx.commit().unwrap();
    assert_eq!(count(&writer), 3);
    assert_eq!(cursor(&writer), "2000");
    let mut tx = writer.transaction().unwrap();
    let receipt = retained
        .stage_personal_rows(&mut tx, &p, &mut |_| Ok(()))
        .unwrap();
    assert_eq!(receipt.counts(), (0, 3, 0));
    assert_eq!(cursor(&tx), "2000");
    tx.rollback().unwrap();
}
#[test]
fn selected_max_stage_refuses_stale_cursor_foreign_peer_and_failed_guard() {
    let (_fixture, mut writer, store) = fixture();
    let owner = owner(&store);
    let source = owner
        .observe_configured_connected_poll_source(&store)
        .unwrap();
    let mut c = ConnectedPollCursor::default();
    let batch = source.next_batch(&mut c).unwrap();
    let retained =
        retain_selected_max(&store, &owner, batch.max_slot(0).unwrap().unwrap()).unwrap();
    let p = page("current");
    let mut tx = writer.transaction().unwrap();
    tx.execute("UPDATE user_preferences SET value='9999'", [])
        .unwrap();
    assert!(retained
        .stage_personal_rows(&mut tx, &p, &mut |_| Ok(()))
        .is_err());
    assert_eq!(count(&tx), 1);
    tx.rollback().unwrap();
    let mut tx = writer.transaction().unwrap();
    tx.execute(
        "UPDATE conversations SET peer_id='9' WHERE user_id='fixture-owner'",
        [],
    )
    .unwrap();
    assert!(retained
        .stage_personal_rows(&mut tx, &p, &mut |_| Ok(()))
        .is_err());
    assert_eq!(count(&tx), 1);
    tx.rollback().unwrap();
    let mut tx = writer.transaction().unwrap();
    let mut guard = |db: &Connection| {
        if count(db) > 1 {
            Err(InboundWriteError::Readback)
        } else {
            Ok(())
        }
    };
    assert!(retained
        .stage_personal_rows(&mut tx, &p, &mut guard)
        .is_err());
    assert_eq!(count(&tx), 1);
    assert_eq!(cursor(&tx), "2000");
    tx.commit().unwrap();
    assert_eq!(count(&writer), 1);
    assert_eq!(cursor(&writer), "2000");
}

#[test]
fn complete_selected_max_page_stages_cursor_only_with_full_text_effect_readback() {
    let (_fixture, mut writer, store) = fixture();
    let owner = owner(&store);
    let source = owner
        .observe_configured_connected_poll_source(&store)
        .unwrap();
    let mut c = ConnectedPollCursor::default();
    let batch = source.next_batch(&mut c).unwrap();
    let retained =
        retain_selected_max(&store, &owner, batch.max_slot(0).unwrap().unwrap()).unwrap();
    let p = page("current");
    let mut tx = writer.transaction().unwrap();
    let receipt = retained
        .stage_complete_personal_page(&mut tx, &p, &mut |_| Ok(()))
        .unwrap();
    assert_eq!(receipt.counts(), (2, 1, 0));
    assert_eq!(
        receipt.cursor_readback(),
        ("max-personal:max:77:0", Some("3000"), true)
    );
    assert_eq!(count(&tx), 3);
    assert_eq!(cursor(&tx), "3000");
    let event: (String, i64, i64) = tx
        .query_row(
            "SELECT message_id,eligible,reconciled FROM workspace_events",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(event, ("max:77|0:3".into(), 1, 0));
    let title: String = tx
        .query_row(
            "SELECT name FROM contact_names WHERE sender='chat:max:77:0'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(title, "Избранное");
    tx.rollback().unwrap();
    assert_eq!(count(&writer), 1);
    assert_eq!(cursor(&writer), "2000");
    let mut tx = writer.transaction().unwrap();
    let mut guard = |db: &Connection| {
        if count(db) > 1 {
            Err(InboundWriteError::Readback)
        } else {
            Ok(())
        }
    };
    assert!(retained
        .stage_complete_personal_page(&mut tx, &p, &mut guard)
        .is_err());
    assert_eq!(count(&tx), 1);
    assert_eq!(cursor(&tx), "2000");
    tx.commit().unwrap();
    let mut tx = writer.transaction().unwrap();
    // The shared capture is an initial poll (no prior cursor). This writer
    // already has cursor 2000, so that capture is outside its selected scope.
    assert!(matches!(
        retained.stage_personal_rows(&mut tx, &page("attachment"), &mut |_| Ok(())),
        Err(InboundWriteError::Scope)
    ));
    // Re-project the same observed raw rows with the writer's actual prior,
    // rather than altering a completed projection or bypassing the CAS guard.
    let attachment = raw_page_with_prior("attachment", true, Some("2000"));
    assert_eq!(attachment.prior_cursor.as_deref(), Some("2000"));
    assert!(attachment.rows.iter().any(|row| row.attachments_present));
    assert!(matches!(
        retained.stage_personal_rows(&mut tx, &attachment, &mut |_| Ok(())),
        Err(InboundWriteError::Unsupported)
    ));
    let skipped = raw_page_with_prior("skipped", true, Some("2000"));
    assert_eq!(skipped.prior_cursor.as_deref(), Some("2000"));
    assert!(skipped.skipped > 0);
    assert!(matches!(
        retained.stage_complete_personal_page(&mut tx, &skipped, &mut |_| Ok(())),
        Err(InboundWriteError::Unsupported)
    ));
    assert_eq!(count(&tx), 1);
    let attachments: i64 = tx
        .query_row("SELECT COUNT(*) FROM message_attachments", [], |r| r.get(0))
        .unwrap();
    assert_eq!(attachments, 0);
    assert_eq!(cursor(&tx), "2000");
    tx.rollback().unwrap();
}

#[test]
fn complete_selected_max_first_contact_uses_observed_group_kind_and_native_peer() {
    use sha2::{Digest, Sha256};
    let (_fixture, mut writer, store) = fixture();
    let owner = owner(&store);
    let source = owner
        .observe_configured_connected_poll_source(&store)
        .unwrap();
    let mut c = ConnectedPollCursor::default();
    let batch = source.next_batch(&mut c).unwrap();
    let retained =
        retain_selected_max(&store, &owner, batch.max_slot(0).unwrap().unwrap()).unwrap();
    let p = page("group");
    let mut tx = writer.transaction().unwrap();
    let receipt = retained
        .stage_complete_personal_page(&mut tx, &p, &mut |_| Ok(()))
        .unwrap();
    let key = "max:max:77:-9";
    let cid = format!(
        "conv_{}",
        &format!(
            "{:x}",
            Sha256::digest(format!("fixture-owner\0{key}").as_bytes())
        )[..24]
    );
    let row:(String,String,String,String,String,Option<String>,String)=tx.query_row("SELECT id,conversation_key,peer_id,conversation_kind,route_id,identity_id,response_mode FROM conversations WHERE peer_id='-9'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))).unwrap();
    assert_eq!(
        row,
        (
            cid,
            key.into(),
            "-9".into(),
            "group".into(),
            "max".into(),
            None,
            "approve".into()
        )
    );
    assert_eq!(
        receipt.cursor_readback(),
        ("max-personal:max:77:-9", Some("4000"), true)
    );
    tx.rollback().unwrap();
    let mut tx = writer.transaction().unwrap();
    tx.execute("INSERT INTO conversations VALUES('fixture-owner','ambiguous','max','max:77','-9','group','wrong:key','88','max',NULL,'approve',0)",[]).unwrap();
    assert!(retained
        .stage_complete_personal_page(&mut tx, &p, &mut |_| Ok(()))
        .is_err());
    assert_eq!(count(&tx), 1);
    let n: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM user_preferences WHERE key='max-personal:max:77:-9'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0);
    tx.rollback().unwrap();
}

#[test]
fn incomplete_selected_max_page_commits_rows_without_advancing_cursor() {
    let (_fixture, mut writer, store) = fixture();
    let owner = owner(&store);
    let source = owner
        .observe_configured_connected_poll_source(&store)
        .unwrap();
    let mut c = ConnectedPollCursor::default();
    let batch = source.next_batch(&mut c).unwrap();
    let retained =
        retain_selected_max(&store, &owner, batch.max_slot(0).unwrap().unwrap()).unwrap();
    let p = raw_page("current", false);
    let mut tx = writer.transaction().unwrap();
    let staged = retained
        .stage_complete_personal_page(&mut tx, &p, &mut |_| Ok(()))
        .unwrap();
    assert_eq!(
        staged.cursor_readback(),
        ("max-personal:max:77:0", Some("2000"), false)
    );
    tx.commit().unwrap();
    let receipt = retained
        .verify_complete_personal_page(staged, &writer, &p, &mut |_| Ok(()))
        .unwrap();
    assert_eq!(receipt.counts(), (2, 1, 0));
    assert_eq!(count(&writer), 3);
    assert_eq!(cursor(&writer), "2000");
}

#[test]
fn selected_max_postcommit_requires_actual_commit_and_current_scope() {
    let (_fixture, mut writer, store) = fixture();
    let owner = owner(&store);
    let source = owner
        .observe_configured_connected_poll_source(&store)
        .unwrap();
    let mut c = ConnectedPollCursor::default();
    let batch = source.next_batch(&mut c).unwrap();
    let retained =
        retain_selected_max(&store, &owner, batch.max_slot(0).unwrap().unwrap()).unwrap();
    let p = page("current");
    let mut tx = writer.transaction().unwrap();
    let staged = retained
        .stage_complete_personal_page(&mut tx, &p, &mut |_| Ok(()))
        .unwrap();
    tx.rollback().unwrap();
    assert!(retained
        .verify_complete_personal_page(staged, &writer, &p, &mut |_| Ok(()))
        .is_err());
    let mut tx = writer.transaction().unwrap();
    let staged = retained
        .stage_complete_personal_page(&mut tx, &p, &mut |_| Ok(()))
        .unwrap();
    tx.commit().unwrap();
    assert!(retained
        .verify_complete_personal_page(staged, &writer, &p, &mut |_| Err(InboundWriteError::Scope))
        .is_err());
}

#[test]
fn actual_selected_max_attachment_page_commit_and_readback_normalized_rows() {
    let (_fixture, mut writer, store) = fixture();
    writer.execute("INSERT INTO user_preferences VALUES('fixture-owner','max-personal:max:77:-9','2000',0)",[]).unwrap();
    let owner = owner(&store);
    let source = owner
        .observe_configured_connected_poll_source(&store)
        .unwrap();
    let mut c = ConnectedPollCursor::default();
    let batch = source.next_batch(&mut c).unwrap();
    let retained =
        retain_selected_max(&store, &owner, batch.max_slot(0).unwrap().unwrap()).unwrap();
    let case: Value = serde_json::from_str(include_str!(
        "../../userio-max-adapter/tests/fixtures/max_personal_attachment_legacy.json"
    ))
    .unwrap();
    let raw = ObservedPersonalPeer {
        peer_id: case["peer"].as_i64().unwrap(),
        raw_chat: wire(&case["chat"]),
        raw_rows: case["raw_rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(wire)
            .collect(),
        prior_cursor: case["prior"].as_str().map(str::to_owned),
        candidate_cursor: case["candidate"].as_i64(),
        reached: true,
    };
    let p = project_personal_ingress(&raw, "max:77", "77").unwrap();
    let mut tx = writer.transaction().unwrap();
    let staged = retained
        .stage_complete_personal_page(&mut tx, &p, &mut |_| Ok(()))
        .unwrap();
    let got: Vec<(
        i64,
        String,
        String,
        String,
        Option<i64>,
        Option<String>,
        Option<String>,
        String,
    )> = {
        let mut statement=tx.prepare("SELECT idx,kind,content_type,filename,size,src,attachment_id,provider_ref FROM message_attachments WHERE user_id='fixture-owner' AND source='max' AND message_id='max:77|-9:22' ORDER BY idx").unwrap();
        statement
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    let expected = case["expected"][0]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, a)| {
            (
                i as i64,
                a["kind"].as_str().unwrap().to_owned(),
                a["content_type"]
                    .as_str()
                    .unwrap_or("application/octet-stream")
                    .to_owned(),
                a["filename"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("attachment-{i}")),
                a["size"].as_i64(),
                a["src"].as_str().map(str::to_owned),
                a["attachment_id"].as_str().map(str::to_owned),
                "{'chat_id': '-9', 'message_id': '22'}".to_owned(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(got, expected);
    assert_eq!(
        staged.cursor_readback(),
        ("max-personal:max:77:-9", Some("3000"), true)
    );
    tx.commit().unwrap();
    let receipt = retained
        .verify_complete_personal_page(staged, &writer, &p, &mut |_| Ok(()))
        .unwrap();
    assert_eq!(receipt.counts(), (2, 0, 0));
    let body: String = writer
        .query_row(
            "SELECT body FROM messages WHERE message_id='max:77|-9:22'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(body, "");
    let n: i64 = writer
        .query_row(
            "SELECT COUNT(*) FROM message_attachments WHERE message_id='max:77|-9:23'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0);
}
