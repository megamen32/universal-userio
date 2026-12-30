//! Test-only MAX stored fallback dispatcher projection. It does not activate
//! a route or claim provider-backed/configured read or media effects.
use super::{db, read, Fixture, Unavailable, VerifiedMaxRead};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

struct VerifiedStoredFallback<'a> {
    request: &'a VerifiedMaxRead<'a>,
    // Existing dispatcher must already have observed configured_read absent;
    // a missing or failed configured connector is not assumed to be fallback.
    configured_read_absent: bool,
}
fn project(
    tx: &Connection,
    f: &VerifiedMaxRead<'_>,
    fallback: &VerifiedStoredFallback<'_>,
) -> Result<Value, Unavailable> {
    if !std::ptr::eq(f, fallback.request)
        || !fallback.configured_read_absent
        || !f.read_allowed
        || f.ignored
        || f.tool != "userio.channels.read"
        || f.source != "max"
    {
        return Err(Unavailable::Refused);
    }
    let base:Option<Value>=db(tx.query_row(
        "SELECT m.source,m.message_id,m.conversation_id,m.sender,m.body,m.direction,
                m.received_at,m.seen_at,m.edited_at,m.provider_read,m.provider_reply_to,m.provider_thread_id
         FROM messages m JOIN conversations c ON c.user_id=m.user_id AND c.id=m.conversation_id
         WHERE m.user_id=? AND m.source='max' AND m.message_id=? AND m.conversation_id=?
         AND c.source='max' AND c.account_ref=? AND c.peer_id=? AND m.deleted_at IS NULL",
        params![f.owner.user_id(),f.message,f.conversation,f.account,f.peer],|r|{
            let body:String=r.get(4)?;
            Ok(json!({"source":r.get::<_,String>(0)?,"message_id":r.get::<_,String>(1)?,
                "conversation_id":r.get::<_,String>(2)?,"sender":r.get::<_,String>(3)?,
                "body":body.chars().take(65_536).collect::<String>(),"direction":r.get::<_,String>(5)?,
                "received_at":r.get::<_,f64>(6)?,"seen_at":r.get::<_,Option<f64>>(7)?,
                "edited_at":r.get::<_,Option<f64>>(8)?,"provider_read":r.get::<_,Option<i64>>(9)?,
                "provider_reply_to":r.get::<_,String>(10)?,"provider_thread_id":r.get::<_,String>(11)?}))
        }).optional())?;
    let Some(mut message) = base else {
        return Err(Unavailable::Refused);
    };
    if message["received_at"].as_f64() != Some(f.timestamp) {
        return Err(Unavailable::Refused);
    }
    let mut statement = db(tx.prepare(
        "SELECT idx,kind,content_type,filename,size,src,attachment_id,provider_ref,
        transcript,transcription_status,transcription_model,provider_media_id
        FROM message_attachments WHERE user_id=?1 AND source='max' AND message_id=?2 ORDER BY idx",
    ))?;
    let rows=db(statement.query_map(params![f.owner.user_id(),f.message],|r|{
        let mut row=json!({"idx":r.get::<_,i64>(0)?,"kind":r.get::<_,String>(1)?,"content_type":r.get::<_,String>(2)?,
            "filename":r.get::<_,String>(3)?,"size":r.get::<_,Option<i64>>(4)?,"src":r.get::<_,Option<String>>(5)?,
            "attachment_id":r.get::<_,Option<String>>(6)?,"provider_ref":r.get::<_,Option<String>>(7)?,
            "transcript":r.get::<_,Option<String>>(8)?,"transcription_status":r.get::<_,Option<String>>(9)?,
            "transcription_model":r.get::<_,Option<String>>(10)?});
        if let Some(id)=r.get::<_,Option<String>>(11)?{row["provider_media_id"]=json!(id);}
        Ok(row)
    }))?;
    let attachments = db(rows.collect::<rusqlite::Result<Vec<_>>>())?;
    if attachments
        .iter()
        .any(|a| a["transcript"].as_str().is_some_and(|s| !s.is_empty()))
    {
        return Err(Unavailable::Refused);
    }
    if !attachments.is_empty() {
        message["attachments"] = json!(attachments);
    }
    // The existing private MAX association evaluator reads exact current
    // identity and historical receipt on this same transaction.
    if let Some(association) = read(tx, f)? {
        message["task_reply_association"] = association;
    }
    Ok(json!({"ok":true,"message":message}))
}
impl Fixture {
    fn new_projection() -> rusqlite::Result<Self> {
        let fixture = Self::new()?;
        fixture
            .db
            .execute_batch(include_str!("../tests/fixtures/max_message_projection.sql"))?;
        Ok(fixture)
    }
    fn project(
        &self,
        f: &VerifiedMaxRead<'_>,
        fallback: &VerifiedStoredFallback<'_>,
    ) -> Result<Value, Unavailable> {
        let query_only: i64 = db(self.db.query_row("PRAGMA query_only", [], |r| r.get(0)))?;
        if query_only != 1 {
            return Err(Unavailable::Refused);
        }
        let tx = db(self.db.unchecked_transaction())?;
        let result = project(&tx, f, fallback)?;
        db(tx.commit())?;
        Ok(result)
    }
}

#[test]
fn same_snapshot_base_metadata_and_association_without_content() {
    use super::seed;
    use crate::AdmittedOwner;
    let owner = AdmittedOwner::from_admission("fixture-owner").unwrap();
    let f = VerifiedMaxRead {
        owner: &owner,
        tool: "userio.channels.read",
        source: "max",
        account: "max:fixture",
        conversation: "fixture-chat",
        peer: "peer",
        message: "fixture-in",
        timestamp: 123.0,
        read_allowed: true,
        ignored: false,
    };
    let mut fallback = VerifiedStoredFallback {
        request: &f,
        configured_read_absent: false,
    };
    let fixture = Fixture::new_projection().unwrap();
    seed(&fixture, "fixture-owner", false, true);
    assert_eq!(fixture.project(&f, &fallback), Err(Unavailable::Refused));
    fixture.db.execute_batch("PRAGMA query_only=ON;").unwrap();
    assert_eq!(fixture.project(&f, &fallback), Err(Unavailable::Refused));
    fallback.configured_read_absent = true;
    let full = fixture.project(&f, &fallback).unwrap();
    let expected: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/max_message_projection.json"
    ))
    .unwrap();
    assert_eq!(full, expected);
    let absent = Fixture::new_projection().unwrap();
    absent.db.execute_batch("UPDATE messages SET provider_reply_to='' WHERE message_id='fixture-in'; PRAGMA query_only=ON;").unwrap();
    let without = absent.project(&f, &fallback).unwrap();
    assert!(without["message"].get("task_reply_association").is_none());
    let ambiguous = Fixture::new_projection().unwrap();
    seed(&ambiguous, "fixture-owner", true, true);
    ambiguous.db.execute_batch("PRAGMA query_only=ON;").unwrap();
    assert_eq!(
        ambiguous.project(&f, &fallback).unwrap()["message"]["task_reply_association"],
        json!({"status":"unresolved","reason":"multiple_exact_operation_receipts"})
    );
    assert!(fixture
        .db
        .execute("UPDATE messages SET body='forbidden'", [])
        .is_err());
}

#[path = "max_mcp_media_fixture.rs"]
mod media_finalizer;
