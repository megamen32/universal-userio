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

// Compose the existing legacy draft record in the already-admitted
// conversation detail, not a new route. This is the no-saved-context
// subset: context provenance requires a separate exact observed fingerprint.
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
    let has_context:bool=db(tx.query_row("SELECT EXISTS(SELECT 1 FROM draft_context_snapshots WHERE user_id=? AND draft_id=? AND conversation_id=?)",
        params![detail.owner.user_id(),draft.draft,detail.canonical],|r|r.get(0)))?;
    if has_context {
        return Err(Unavailable::MissingOrChanged);
    }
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
    base["reply_to"] = Value::Null;
    base["context_status"] = json!("unknown");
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
        Err(Unavailable::MissingOrChanged)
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
