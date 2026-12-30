//! Test-only conversation draft history fields, no provider/reconciliation,
//! receipt issuance, expiry effect, claim, retry or public route. The event
//! table has no operation/generation/receipt columns; history is not proof
//! that any event belongs to the current attempt.
use crate::AdmittedOwner;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

struct VerifiedDetail<'a> {
    owner: &'a AdmittedOwner<'a>,
    raw_conversation: &'a str,
    canonical: &'a str,
    account: &'a str,
    source: &'a str,
    peer: &'a str,
    admitted: bool,
}
struct ObservedDraft<'a> {
    detail: &'a VerifiedDetail<'a>,
    owner: &'a str,
    draft: &'a str,
    status: &'a str,
    generation: i64,
    receipt: &'a str,
    expiry_completed: bool,
}
#[derive(Debug, PartialEq)]
enum Unavailable {
    MissingOrChanged,
    InvalidEvidence,
    Storage,
}
fn db<T>(r: rusqlite::Result<T>) -> Result<T, Unavailable> {
    r.map_err(|_| Unavailable::Storage)
}
fn evidence(raw: &str) -> Result<Value, Unavailable> {
    serde_json::from_str(if raw.is_empty() { "{}" } else { raw })
        .map_err(|_| Unavailable::InvalidEvidence)
}
fn project(
    tx: &Connection,
    detail: &VerifiedDetail<'_>,
    draft: &ObservedDraft<'_>,
) -> Result<Value, Unavailable> {
    if !detail.admitted
        || !draft.expiry_completed
        || !std::ptr::eq(draft.detail, detail)
        || draft.owner != detail.owner.user_id()
        || [
            detail.raw_conversation,
            detail.canonical,
            detail.account,
            detail.source,
            detail.peer,
            draft.draft,
        ]
        .iter()
        .any(|v| v.is_empty())
    {
        return Err(Unavailable::MissingOrChanged);
    }
    let row:Option<(String,String,i64,String,String)>=db(tx.query_row(
        "SELECT d.status,COALESCE(d.outbox_receipt,''),d.delivery_attempt_generation,
                d.delivery_evidence_json,c.id
         FROM drafts d JOIN conversations c ON d.user_id=c.user_id AND d.conversation_id=c.id
         WHERE d.user_id=?1 AND d.id=?2 AND d.conversation_id=?3
          AND c.id=COALESCE((SELECT canonical_id FROM phone_conversation_aliases WHERE user_id=?1 AND old_id=?4),?4)
          AND c.account_ref=?5 AND c.source=?6 AND c.peer_id=?7",
        params![detail.owner.user_id(),draft.draft,detail.canonical,detail.raw_conversation,
            detail.account,detail.source,detail.peer],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional())?;
    let Some((status, receipt, generation, current, canonical)) = row else {
        return Err(Unavailable::MissingOrChanged);
    };
    if status != draft.status
        || generation != draft.generation
        || receipt != draft.receipt
        || canonical != detail.canonical
    {
        return Err(Unavailable::MissingOrChanged);
    }
    let current = evidence(&current)?;
    let mut statement = db(tx.prepare(
        "SELECT checked_at,automatic,previous_status,previous_delivery_state,new_status,
                new_delivery_state,resolution,reason,evidence_json
         FROM draft_delivery_reconciliation_events WHERE user_id=? AND draft_id=?
         ORDER BY event_id DESC LIMIT 20",
    ))?;
    let mut rows = db(statement.query(params![detail.owner.user_id(), draft.draft]))?;
    let mut history = Vec::new();
    while let Some(row) = db(rows.next())? {
        let checked_at: f64 = db(row.get(0))?;
        if !checked_at.is_finite() {
            return Err(Unavailable::InvalidEvidence);
        }
        let raw: String = db(row.get(8))?;
        history.push(json!({"checked_at":checked_at,"automatic":db(row.get::<_,i64>(1))?!=0,
            "previous_status":db(row.get::<_,String>(2))?,"previous_delivery_state":db(row.get::<_,String>(3))?,
            "new_status":db(row.get::<_,String>(4))?,"new_delivery_state":db(row.get::<_,String>(5))?,
            "resolution":db(row.get::<_,String>(6))?,"reason":db(row.get::<_,String>(7))?,
            "evidence":evidence(&raw)?}));
    }
    // Same exact legacy field shape; only the already verified base draft
    // may consume it. No sent/retry claims, no inferred attempt association.
    Ok(json!({"delivery_evidence":current,"delivery_history":history}))
}

struct Fixture {
    db: Connection,
}
impl Fixture {
    fn new() -> rusqlite::Result<Self> {
        let db = Connection::open_in_memory()?;
        db.execute_batch(include_str!("../tests/fixtures/draft_delivery_history.sql"))?;
        Ok(Self { db })
    }
    fn read(
        &self,
        detail: &VerifiedDetail<'_>,
        draft: &ObservedDraft<'_>,
    ) -> Result<Value, Unavailable> {
        let query_only: i64 = db(self.db.query_row("PRAGMA query_only", [], |row| row.get(0)))?;
        if query_only != 1 {
            return Err(Unavailable::MissingOrChanged);
        }
        let tx = db(self.db.unchecked_transaction())?;
        let result = project(&tx, detail, draft)?;
        db(tx.commit())?;
        Ok(result)
    }
}

// Python's repr and locked serde_json/zmij both choose shortest
// round-tripping decimal values. Preserve the old exact quarter-second
// domain. For modern positive 10-digit timestamps admit additional plain
// decimals only when the neighboring values on the same decimal grid
// cannot round-trip to this binary64. Then the shortest value is unique;
// a Python/formatter tie cannot silently change the fingerprint bytes.
fn context_time(v: f64) -> Result<f64, Unavailable> {
    if !v.is_finite() || (v == 0.0 && v.is_sign_negative()) {
        return Err(Unavailable::InvalidEvidence);
    }
    if v.abs() <= 1_000_000_000_000.0 && (v * 4.0).fract() == 0.0 {
        return Ok(v);
    }
    // Keep away from digit-count/exponent boundaries. Outside this
    // ordinary timestamp range we have not proved formatting equivalence.
    if !(1_000_000_001.0..=9_999_999_999.0).contains(&v) {
        return Err(Unavailable::InvalidEvidence);
    }
    let raw = serde_json::to_string(&v).map_err(|_| Unavailable::InvalidEvidence)?;
    let (whole, fraction) = raw.split_once('.').ok_or(Unavailable::InvalidEvidence)?;
    if whole.len() != 10
        || !(1..=8).contains(&fraction.len())
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err(Unavailable::InvalidEvidence);
    }
    let scale = fraction.len();
    let divisor = 10u64.pow(scale as u32);
    let coefficient = format!("{whole}{fraction}")
        .parse::<u64>()
        .map_err(|_| Unavailable::InvalidEvidence)?;
    for neighbor in [coefficient - 1, coefficient + 1] {
        let candidate = format!(
            "{whole}.{fraction:0width$}",
            whole = neighbor / divisor,
            fraction = neighbor % divisor,
            width = scale
        );
        let candidate = candidate
            .parse::<f64>()
            .map_err(|_| Unavailable::InvalidEvidence)?;
        if candidate.to_bits() == v.to_bits() {
            return Err(Unavailable::InvalidEvidence);
        }
    }
    Ok(v)
}

fn read_context(
    tx: &Connection,
    detail: &VerifiedDetail<'_>,
    draft: &ObservedDraft<'_>,
) -> Result<(Value, &'static str), Unavailable> {
    use sha2::{Digest, Sha256};
    let row:Option<(String,String)>=db(tx.query_row("SELECT conversation_id,context_json FROM draft_context_snapshots WHERE user_id=? AND draft_id=?",
        params![detail.owner.user_id(),draft.draft],|r|Ok((r.get(0)?,r.get(1)?))).optional())?;
    let Some((chat, raw)) = row else {
        return Ok((Value::Null, "unknown"));
    };
    if chat != detail.canonical {
        return Err(Unavailable::MissingOrChanged);
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Saved {
        source: String,
        message_id: String,
        body: String,
        received_at: serde_json::Number,
        fingerprint: String,
    }
    // Typed fields reject duplicate/unknown fields rather than taking the
    // last value from an ambiguous stored object.
    let saved: Saved = serde_json::from_str(&raw).map_err(|_| Unavailable::InvalidEvidence)?;
    let source = saved.source.as_str();
    let message = saved.message_id.as_str();
    let preview = saved.body.as_str();
    let saved_time = saved
        .received_at
        .as_f64()
        .filter(|_| saved.received_at.is_f64())
        .ok_or(Unavailable::InvalidEvidence)?;
    let fingerprint = saved.fingerprint.as_str();
    if source != detail.source
        || message.is_empty()
        || fingerprint.len() != 64
        || !fingerprint
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err(Unavailable::InvalidEvidence);
    }
    // Existing legacy snapshot resolves the already-canonical ID once
    // again. Refuse an inconsistent second hop rather than read another chat.
    let alias: Option<String> = db(tx
        .query_row(
            "SELECT canonical_id FROM phone_conversation_aliases WHERE user_id=? AND old_id=?",
            params![detail.owner.user_id(), detail.canonical],
            |r| r.get(0),
        )
        .optional())?;
    if alias.as_deref().is_some_and(|id| id != detail.canonical) {
        return Err(Unavailable::MissingOrChanged);
    }
    let row: Option<(
        String,
        String,
        String,
        String,
        f64,
        Option<f64>,
        Option<f64>,
    )> = db(tx
        .query_row(
            "SELECT source,message_id,body,direction,received_at,edited_at,deleted_at FROM messages
         WHERE user_id=? AND conversation_id=? AND source=? AND message_id=?",
            params![detail.owner.user_id(), detail.canonical, source, message],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional())?;
    let Some((anchor_source, anchor_id, body, direction, at, edited, deleted)) = row else {
        return Err(Unavailable::MissingOrChanged);
    };
    if deleted.is_some()
        || context_time(at)? != context_time(saved_time)?
        || body.chars().take(1000).collect::<String>() != preview
    {
        return Err(Unavailable::MissingOrChanged);
    }
    let edited = edited.map(context_time).transpose()?;
    let anchor = json!({"body":body,"deleted_at":null,"direction":direction,"edited_at":edited,"message_id":anchor_id,"received_at":at,"source":anchor_source});
    let latest:Option<(String,String,String,String,f64,Option<f64>)>=db(tx.query_row(
        "SELECT source,message_id,body,direction,received_at,edited_at FROM messages
         WHERE user_id=? AND conversation_id=? AND deleted_at IS NULL ORDER BY received_at DESC,rowid DESC LIMIT 1",
        params![detail.owner.user_id(),detail.canonical],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional())?;
    let Some((source_latest, id_latest, body_latest, direction_latest, at_latest, edited_latest)) =
        latest
    else {
        return Err(Unavailable::MissingOrChanged);
    };
    if source_latest != detail.source {
        return Err(Unavailable::MissingOrChanged);
    }
    let latest = json!({"body":body_latest,"direction":direction_latest,"edited_at":edited_latest.map(context_time).transpose()?,
        "message_id":id_latest,"received_at":context_time(at_latest)?,"source":source_latest});
    let canonical = serde_json::to_string(&json!([anchor, latest]))
        .map_err(|_| Unavailable::InvalidEvidence)?;
    let observed = format!("{:x}", Sha256::digest(canonical.as_bytes()));
    let status = if observed == fingerprint {
        "current"
    } else {
        "stale"
    };
    Ok((
        json!({"source":source,"message_id":message,"body":preview,"received_at":saved_time}),
        status,
    ))
}
// Compose the existing legacy draft record in the already-admitted
// conversation detail, not a new route. Saved context is exposed only
// when the narrower same-scope fingerprint read above is supported.
fn detail_draft(
    tx: &Connection,
    detail: &VerifiedDetail<'_>,
    draft: &ObservedDraft<'_>,
) -> Result<Value, Unavailable> {
    let history = project(tx, detail, draft)?;
    let base:Option<Value>=db(tx.query_row(
        "SELECT id,body,status,COALESCE(outbox_receipt,''),created_at,sending_at,delivery_state,
                delivery_attempts,delivery_next_check_at,delivery_last_checked_at,delivery_reason
         FROM drafts WHERE user_id=?1 AND id=?2 AND conversation_id=?3",
        params![detail.owner.user_id(),draft.draft,detail.canonical],|r|{
            Ok(json!({"id":r.get::<_,String>(0)?,"body":r.get::<_,String>(1)?,"status":r.get::<_,String>(2)?,
                "outbox_receipt":r.get::<_,String>(3)?,"created_at":r.get::<_,f64>(4)?,"sending_at":r.get::<_,Option<f64>>(5)?,
                "delivery_state":r.get::<_,String>(6)?,"delivery_attempts":r.get::<_,i64>(7)?,
                "delivery_next_check_at":r.get::<_,Option<f64>>(8)?,"delivery_last_checked_at":r.get::<_,Option<f64>>(9)?,
                "delivery_reason":r.get::<_,String>(10)?}))
        }).optional())?;
    let Some(mut base) = base else {
        return Err(Unavailable::MissingOrChanged);
    };
    let (reply_to, context_status) = read_context(tx, detail, draft)?;
    // Preserve legacy marker only for a current approved receipt; historical
    // events are never consulted for this field. Do not present inconsistent
    // approved-without-receipt rows as sent.
    if base["status"] == "approved"
        && (draft.receipt.trim().is_empty()
            || !matches!(
                base["delivery_state"].as_str(),
                Some("delivered" | "scheduled")
            ))
    {
        return Err(Unavailable::MissingOrChanged);
    }
    let sent = base["status"] == "approved" && base["delivery_state"] != "scheduled";
    base["sent"] = json!(sent);
    base["reply_to"] = reply_to;
    base["context_status"] = json!(context_status);
    base.as_object_mut()
        .ok_or(Unavailable::MissingOrChanged)?
        .extend(
            history
                .as_object()
                .ok_or(Unavailable::InvalidEvidence)?
                .clone(),
        );
    Ok(base)
}
impl Fixture {
    fn new_detail() -> rusqlite::Result<Self> {
        let fixture = Self::new()?;
        fixture
            .db
            .execute_batch(include_str!("../tests/fixtures/draft_detail_history.sql"))?;
        Ok(fixture)
    }
    fn read_detail(
        &self,
        detail: &VerifiedDetail<'_>,
        draft: &ObservedDraft<'_>,
    ) -> Result<Value, Unavailable> {
        let query_only: i64 = db(self.db.query_row("PRAGMA query_only", [], |row| row.get(0)))?;
        if query_only != 1 {
            return Err(Unavailable::MissingOrChanged);
        }
        let tx = db(self.db.unchecked_transaction())?;
        let result = detail_draft(&tx, detail, draft)?;
        db(tx.commit())?;
        Ok(result)
    }
}
#[test]
fn same_snapshot_composes_exact_legacy_draft_record_or_refuses_saved_context() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let detail = VerifiedDetail {
        owner: &owner,
        raw_conversation: "alias",
        canonical: "chat",
        account: "account",
        source: "telegram",
        peer: "peer",
        admitted: true,
    };
    let mut draft = ObservedDraft {
        detail: &detail,
        owner: "fictional-owner",
        draft: "draft",
        status: "delivery_unknown",
        generation: 2,
        receipt: "",
        expiry_completed: true,
    };
    let fixture = Fixture::new_detail().unwrap();
    fixture.db.execute_batch("PRAGMA query_only=ON;").unwrap();
    let expected: Value =
        serde_json::from_str(include_str!("../tests/fixtures/draft_detail_history.json")).unwrap();
    assert_eq!(fixture.read_detail(&detail, &draft), Ok(expected));
    draft.generation = 1;
    assert_eq!(
        fixture.read_detail(&detail, &draft),
        Err(Unavailable::MissingOrChanged)
    );
    draft.generation = 2;
    let context = Fixture::new_detail().unwrap();
    context.db.execute_batch("INSERT INTO draft_context_snapshots VALUES ('fictional-owner','draft','chat','{}'); PRAGMA query_only=ON;").unwrap();
    assert_eq!(
        context.read_detail(&detail, &draft),
        Err(Unavailable::InvalidEvidence)
    );
}

#[test]
fn latest_history_event_order_same_owner_and_no_attempt_inference() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let detail = VerifiedDetail {
        owner: &owner,
        raw_conversation: "alias",
        canonical: "chat",
        account: "account",
        source: "telegram",
        peer: "peer",
        admitted: true,
    };
    let mut draft = ObservedDraft {
        detail: &detail,
        owner: "fictional-owner",
        draft: "draft",
        status: "delivery_unknown",
        generation: 2,
        receipt: "",
        expiry_completed: false,
    };
    let fixture = Fixture::new().unwrap();
    fixture.db.execute_batch("PRAGMA query_only=ON;").unwrap();
    assert_eq!(
        fixture.read(&detail, &draft),
        Err(Unavailable::MissingOrChanged)
    );
    draft.expiry_completed = true;
    let expected: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/draft_delivery_history.json"
    ))
    .unwrap();
    assert_eq!(fixture.read(&detail, &draft), Ok(expected));
    draft.generation = 1;
    assert_eq!(
        fixture.read(&detail, &draft),
        Err(Unavailable::MissingOrChanged)
    );
    draft.generation = 2;
    draft.receipt = "unrelated";
    assert_eq!(
        fixture.read(&detail, &draft),
        Err(Unavailable::MissingOrChanged)
    );
    assert!(fixture
        .db
        .execute("UPDATE drafts SET status='approved'", [])
        .is_err());
    let malformed = Fixture::new().unwrap();
    malformed.db.execute_batch("UPDATE draft_delivery_reconciliation_events SET evidence_json='invalid' WHERE user_id='fictional-owner' AND reason='fixture-22'; PRAGMA query_only=ON;").unwrap();
    draft.receipt = "";
    assert_eq!(
        malformed.read(&detail, &draft),
        Err(Unavailable::InvalidEvidence)
    );
}

#[test]
fn historical_accepted_event_is_not_current_operation_or_receipt() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let detail = VerifiedDetail {
        owner: &owner,
        raw_conversation: "alias",
        canonical: "chat",
        account: "account",
        source: "telegram",
        peer: "peer",
        admitted: true,
    };
    let mut draft = ObservedDraft {
        detail: &detail,
        owner: "fictional-owner",
        draft: "draft",
        status: "delivery_unknown",
        generation: 2,
        receipt: "",
        expiry_completed: true,
    };
    let fixture = Fixture::new().unwrap();
    fixture.db.execute_batch("INSERT INTO draft_delivery_reconciliation_events(user_id,draft_id,checked_at,automatic,previous_status,previous_delivery_state,new_status,new_delivery_state,resolution,reason,evidence_json) VALUES ('fictional-owner','draft',10,0,'sending','claimed','approved','delivered','accepted','historical fixture','{\"receipt\":\"fictional-old-receipt\",\"operation_id\":\"fictional-old-operation\",\"generation\":1}'); PRAGMA query_only=ON;").unwrap();
    let history = fixture.read(&detail, &draft).unwrap();
    assert_eq!(history["delivery_history"][0]["resolution"], "accepted");
    assert_eq!(
        history["delivery_history"][0]["evidence"]["receipt"],
        "fictional-old-receipt"
    );
    for key in ["receipt", "operation_id", "sent", "retry_allowed"] {
        assert!(history.get(key).is_none());
    }
    draft.receipt = "fictional-old-receipt";
    assert_eq!(
        fixture.read(&detail, &draft),
        Err(Unavailable::MissingOrChanged)
    );
}

#[test]
fn same_owner_saved_context_current_and_stale_without_fabricating_preview() {
    let owner = AdmittedOwner::from_admission("fictional-owner").unwrap();
    let detail = VerifiedDetail {
        owner: &owner,
        raw_conversation: "alias",
        canonical: "chat",
        account: "account",
        source: "telegram",
        peer: "peer",
        admitted: true,
    };
    let draft = ObservedDraft {
        detail: &detail,
        owner: "fictional-owner",
        draft: "draft",
        status: "delivery_unknown",
        generation: 2,
        receipt: "",
        expiry_completed: true,
    };
    let expected: Value =
        serde_json::from_str(include_str!("../tests/fixtures/draft_context_detail.json")).unwrap();
    let fixture = Fixture::new_detail().unwrap();
    fixture.db.execute_batch("INSERT INTO messages VALUES ('fictional-owner','telegram','anchor','chat','текст anchor 🧪','incoming',100.25,NULL,NULL),('fictional-owner','telegram','latest','chat','latest','incoming',101.0,NULL,NULL),('foreign','telegram','foreign','chat','foreign text','incoming',500.0,NULL,NULL);").unwrap();
    fixture
        .db
        .execute(
            "INSERT INTO draft_context_snapshots VALUES ('fictional-owner','draft','chat',?)",
            params![expected["current"]["saved"].to_string()],
        )
        .unwrap();
    fixture.db.execute_batch("PRAGMA query_only=ON;").unwrap();
    let current = fixture.read_detail(&detail, &draft).unwrap();
    assert_eq!(current["reply_to"], expected["current"]["reply_to"]);
    assert_eq!(current["context_status"], "current");
    fixture.db.execute_batch("PRAGMA query_only=OFF; INSERT INTO messages VALUES ('fictional-owner','telegram','newer','chat','newer','incoming',101.0,NULL,NULL); PRAGMA query_only=ON;").unwrap();
    let stale = fixture.read_detail(&detail, &draft).unwrap();
    assert_eq!(stale["reply_to"], expected["stale"]["reply_to"]);
    assert_eq!(stale["context_status"], "stale");
    fixture.db.execute_batch("PRAGMA query_only=OFF; UPDATE messages SET body='different' WHERE user_id='fictional-owner' AND message_id='anchor'; PRAGMA query_only=ON;").unwrap();
    assert_eq!(
        fixture.read_detail(&detail, &draft),
        Err(Unavailable::MissingOrChanged)
    );
    fixture.db.execute_batch("PRAGMA query_only=OFF; UPDATE draft_context_snapshots SET conversation_id='foreign' WHERE user_id='fictional-owner'; PRAGMA query_only=ON;").unwrap();
    assert_eq!(
        fixture.read_detail(&detail, &draft),
        Err(Unavailable::MissingOrChanged)
    );
}

#[path = "draft_context_float_tests.rs"]
mod float_tests;
